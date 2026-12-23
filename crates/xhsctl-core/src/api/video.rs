//! 视频封面与元数据抽取（`extract_video_cover_and_metadata` 的纯 Rust 版）。
//!
//! 对应 `docs/spec/07-api-creator.md` §4.11：
//! - 解析 MP4（ISO BMFF）取首个视频轨的 `avcC`、首帧样本与 `stts` 时长信息；
//! - 用 OpenH264（内置源码编译）解码第一帧，转 RGB 后编码 JPEG 作为封面；
//! - 元数据字段逐字复刻上游（`format: "AVC"`、`BT.709`、音频写死 AAC/48000/双声道）。

use serde_json::{Value, json};

/// 上游 `TRANSCODE_MAX_RETRIES` / `TRANSCODE_RETRY_DELAY`。
pub const TRANSCODE_MAX_RETRIES: usize = 20;
/// 转码轮询间隔（秒）。
pub const TRANSCODE_RETRY_DELAY_SECS: u64 = 3;

struct Mp4VideoInfo {
    width: u32,
    height: u32,
    timescale: u32,
    frame_count: u64,
    total_ticks: u64,
    sample_entry_width: u32,
    sample_entry_height: u32,
    length_size: usize,
    sps: Vec<Vec<u8>>,
    pps: Vec<Vec<u8>>,
    sample_offset: usize,
    sample_size: usize,
}

impl Mp4VideoInfo {
    fn fps(&self) -> f64 {
        if self.timescale == 0 || self.total_ticks == 0 || self.frame_count == 0 {
            return 0.0;
        }
        #[expect(clippy::cast_precision_loss, reason = "媒体计数值 < 2^53")]
        {
            (self.frame_count as f64) * f64::from(self.timescale) / (self.total_ticks as f64)
        }
    }

    fn duration_ms(&self) -> i64 {
        let fps = self.fps();
        if fps <= 0.0 {
            return 0;
        }
        #[expect(clippy::cast_precision_loss, reason = "帧数 < 2^53")]
        #[expect(clippy::cast_possible_truncation, reason = "时长毫秒取整向零截断")]
        {
            ((self.frame_count as f64) / fps * 1000.0) as i64
        }
    }
}

fn fourcc(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn read_u16(data: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_be_bytes(
        data.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

fn read_u32(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        data.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn read_u64(data: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_be_bytes(
        data.get(offset..offset + 8)?.try_into().ok()?,
    ))
}

/// 解析一层 box：返回 `(fourcc, payload)` 列表。
fn child_boxes(data: &[u8]) -> Vec<(u32, &[u8])> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    while offset + 8 <= data.len() {
        let Some(size32) = read_u32(data, offset) else {
            break;
        };
        let kind = fourcc(&data[offset + 4..offset + 8]);
        let (header_len, size) = if size32 == 1 {
            let Some(size64) = read_u64(data, offset + 8) else {
                break;
            };
            (16usize, usize::try_from(size64).unwrap_or(0))
        } else if size32 == 0 {
            (8usize, data.len() - offset)
        } else {
            (8usize, size32 as usize)
        };
        if size < header_len || offset + size > data.len() {
            break;
        }
        out.push((kind, &data[offset + header_len..offset + size]));
        offset += size;
    }
    out
}

fn find_box<'a>(data: &'a [u8], kind: &[u8]) -> Option<&'a [u8]> {
    let target = fourcc(kind);
    child_boxes(data)
        .into_iter()
        .find(|(name, _)| *name == target)
        .map(|(_, payload)| payload)
}

type AvccInfo = (usize, Vec<Vec<u8>>, Vec<Vec<u8>>);

fn parse_avcc(payload: &[u8]) -> Option<AvccInfo> {
    if payload.len() < 7 {
        return None;
    }
    let length_size = usize::from(payload[4] & 0x03) + 1;
    let sps_count = usize::from(payload[5] & 0x1f);
    let mut offset = 6usize;
    let mut sps = Vec::with_capacity(sps_count);
    for _ in 0..sps_count {
        let len = usize::from(read_u16(payload, offset)?);
        offset += 2;
        sps.push(payload.get(offset..offset + len)?.to_vec());
        offset += len;
    }
    let pps_count = usize::from(*payload.get(offset)?);
    offset += 1;
    let mut pps = Vec::with_capacity(pps_count);
    for _ in 0..pps_count {
        let len = usize::from(read_u16(payload, offset)?);
        offset += 2;
        pps.push(payload.get(offset..offset + len)?.to_vec());
        offset += len;
    }
    Some((length_size, sps, pps))
}

fn parse_mp4_video(data: &[u8]) -> Option<Mp4VideoInfo> {
    let moov = find_box(data, b"moov")?;
    for (kind, trak) in child_boxes(moov) {
        if kind != fourcc(b"trak") {
            continue;
        }
        let tkhd = find_box(trak, b"tkhd")?;
        let tkhd_width = read_u32(tkhd, tkhd.len().checked_sub(8)?)? >> 16;
        let tkhd_height = read_u32(tkhd, tkhd.len().checked_sub(4)?)? >> 16;
        let mdia = find_box(trak, b"mdia")?;
        let hdlr = find_box(mdia, b"hdlr")?;
        if hdlr.get(8..12)? != b"vide" {
            continue;
        }
        let mdhd = find_box(mdia, b"mdhd")?;
        let version = *mdhd.first()?;
        let (timescale, _duration) = if version == 1 {
            (read_u32(mdhd, 20)?, read_u64(mdhd, 24)?)
        } else {
            (read_u32(mdhd, 12)?, u64::from(read_u32(mdhd, 16)?))
        };
        let minf = find_box(mdia, b"minf")?;
        let stbl = find_box(minf, b"stbl")?;
        let sample_description = find_box(stbl, b"stsd")?;
        if read_u32(sample_description, 4)? == 0 {
            continue;
        }
        let entries = child_boxes(&sample_description[8..]);
        let Some((_entry_kind, entry)) = entries.first() else {
            continue;
        };
        let entry_width = u32::from(read_u16(entry, 24)?);
        let entry_height = u32::from(read_u16(entry, 26)?);
        let avcc = find_box(entry.get(78..)?, b"avcC")?;
        let (length_size, sps, pps) = parse_avcc(avcc)?;

        // stts：总帧数与总 tick
        let time_to_sample = find_box(stbl, b"stts")?;
        let stts_entries = read_u32(time_to_sample, 4)? as usize;
        let mut frame_count = 0u64;
        let mut total_ticks = 0u64;
        for index in 0..stts_entries {
            let count = u64::from(read_u32(time_to_sample, 8 + index * 8)?);
            let delta = u64::from(read_u32(time_to_sample, 12 + index * 8)?);
            frame_count += count;
            total_ticks += count * delta;
        }
        if frame_count == 0 {
            continue;
        }
        // stsz：首样本长度
        let sample_sizes = find_box(stbl, b"stsz")?;
        let fixed_size = read_u32(sample_sizes, 4)?;
        let sample_size = if fixed_size == 0 {
            read_u32(sample_sizes, 12)? as usize
        } else {
            fixed_size as usize
        };
        // stsc 校验首块每块样本数（只需知道首块存在）
        let sample_to_chunk = find_box(stbl, b"stsc")?;
        let _first_chunk_samples = read_u32(sample_to_chunk, 12)?;
        // stco / co64：首块偏移即首样本偏移
        let sample_offset = if let Some(chunk_offsets) = find_box(stbl, b"stco") {
            if read_u32(chunk_offsets, 4)? == 0 {
                continue;
            }
            read_u32(chunk_offsets, 8)? as usize
        } else if let Some(chunk_offsets64) = find_box(stbl, b"co64") {
            if read_u32(chunk_offsets64, 4)? == 0 {
                continue;
            }
            usize::try_from(read_u64(chunk_offsets64, 8)?).ok()?
        } else {
            continue;
        };
        if sample_offset + sample_size > data.len() {
            continue;
        }
        let width = if tkhd_width > 0 {
            tkhd_width
        } else {
            entry_width
        };
        let height = if tkhd_height > 0 {
            tkhd_height
        } else {
            entry_height
        };
        return Some(Mp4VideoInfo {
            width,
            height,
            timescale,
            frame_count,
            total_ticks,
            sample_entry_width: entry_width,
            sample_entry_height: entry_height,
            length_size,
            sps,
            pps,
            sample_offset,
            sample_size,
        });
    }
    None
}

fn push_annexb_nal(out: &mut Vec<u8>, nal: &[u8]) {
    out.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    out.extend_from_slice(nal);
}

/// AVCC（长度前缀）样本转 Annex-B（起始码）。
fn avcc_to_annexb(sample: &[u8], length_size: usize) -> Result<Vec<u8>, String> {
    if !(1..=4).contains(&length_size) {
        return Err("invalid NAL length size".to_owned());
    }
    let mut out = Vec::with_capacity(sample.len() + 8);
    let mut offset = 0usize;
    while offset + length_size <= sample.len() {
        let mut len = 0usize;
        for byte in &sample[offset..offset + length_size] {
            len = (len << 8) | usize::from(*byte);
        }
        offset += length_size;
        if len == 0 {
            continue;
        }
        let end = offset
            .checked_add(len)
            .filter(|end| *end <= sample.len())
            .ok_or_else(|| "truncated NAL unit".to_owned())?;
        push_annexb_nal(&mut out, &sample[offset..end]);
        offset = end;
    }
    Ok(out)
}

fn decode_first_frame(annexb: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    use openh264::decoder::Decoder;

    let mut decoder = Decoder::new().map_err(|err| format!("video decode failed: {err}"))?;
    let first = decoder
        .decode(annexb)
        .map_err(|err| format!("video cover frame decode failed: {err}"))?;
    if let Some(yuv) = first {
        return Ok(extract_rgb(&yuv));
    }
    // 单帧样本可能被延迟，尝试 flush 一次
    let flushed = decoder
        .decode(&[])
        .map_err(|err| format!("video cover frame decode failed: {err}"))?;
    let Some(yuv) = flushed else {
        return Err("video cover frame decode failed".to_owned());
    };
    Ok(extract_rgb(&yuv))
}

fn extract_rgb(yuv: &openh264::decoder::DecodedYUV<'_>) -> (Vec<u8>, u32, u32) {
    use openh264::formats::YUVSource;
    let (width, height) = yuv.dimensions();
    let mut rgb = vec![0u8; yuv.rgb8_len()];
    yuv.write_rgb8(&mut rgb);
    (
        rgb,
        u32::try_from(width).unwrap_or(0),
        u32::try_from(height).unwrap_or(0),
    )
}

/// 视频元数据 JSON（上游 `extract_video_cover_and_metadata` 的形状）。
#[must_use]
pub fn video_metadata_json(duration_ms: i64, fps: f64, width: u32, height: u32) -> Value {
    let frame_rate = if fps > 0.0 {
        json!((fps * 1000.0).round() / 1000.0)
    } else {
        json!(0)
    };
    json!({
        "video": {
            "bitrate": null,
            "colour_primaries": "BT.709",
            "duration": duration_ms,
            "format": "AVC",
            "frame_rate": frame_rate,
            "height": height,
            "matrix_coefficients": "BT.709",
            "rotation": 0,
            "transfer_characteristics": "BT.709",
            "width": width,
        },
        "audio": {
            "bitrate": null,
            "channels": 2,
            "duration": duration_ms,
            "format": "AAC",
            "sampling_rate": 48000,
        },
    })
}

/// 抽取视频封面 JPEG 与元数据（`extract_video_cover_and_metadata`）。
///
/// # Errors
/// MP4 解析失败、H.264 解码失败或 JPEG 编码失败。
pub fn extract_video_cover_and_metadata(video: &[u8]) -> Result<(Vec<u8>, Value), String> {
    let Some(info) = parse_mp4_video(video) else {
        return Err("video decode failed".to_owned());
    };
    let mut packet = Vec::new();
    for nal in &info.sps {
        push_annexb_nal(&mut packet, nal);
    }
    for nal in &info.pps {
        push_annexb_nal(&mut packet, nal);
    }
    let sample = &video[info.sample_offset..info.sample_offset + info.sample_size];
    let sample_annexb = avcc_to_annexb(sample, info.length_size)?;
    packet.extend_from_slice(&sample_annexb);
    let (rgb, decoded_width, decoded_height) = decode_first_frame(&packet)?;
    let meta_width = if info.width > 0 {
        info.width
    } else if info.sample_entry_width > 0 {
        info.sample_entry_width
    } else {
        decoded_width
    };
    let meta_height = if info.height > 0 {
        info.height
    } else if info.sample_entry_height > 0 {
        info.sample_entry_height
    } else {
        decoded_height
    };
    let crop_width = meta_width.min(decoded_width).max(1) as usize;
    let crop_height = meta_height.min(decoded_height).max(1) as usize;
    let stride = (decoded_width as usize) * 3;
    let mut cropped = Vec::with_capacity(crop_width * crop_height * 3);
    for row in 0..crop_height {
        let start = row * stride;
        let end = start + crop_width * 3;
        let Some(slice) = rgb.get(start..end) else {
            return Err("video cover frame decode failed".to_owned());
        };
        cropped.extend_from_slice(slice);
    }
    let mut jpeg = Vec::new();
    let encoder = jpeg_encoder::Encoder::new(&mut jpeg, 95);
    encoder
        .encode(
            &cropped,
            u16::try_from(crop_width).map_err(|_| "video cover encode failed".to_owned())?,
            u16::try_from(crop_height).map_err(|_| "video cover encode failed".to_owned())?,
            jpeg_encoder::ColorType::Rgb,
        )
        .map_err(|err| format!("video cover encode failed: {err}"))?;
    let metadata = video_metadata_json(info.duration_ms(), info.fps(), meta_width, meta_height);
    Ok((jpeg, metadata))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mp4_box(kind: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + payload.len());
        out.extend_from_slice(
            &u32::try_from(8 + payload.len())
                .expect("size")
                .to_be_bytes(),
        );
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        out
    }

    fn full_box(payload: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; 4];
        out.extend_from_slice(payload);
        out
    }

    /// 用 OpenH264 编码一帧 YUV，产出真实可解码的 H.264 Annex-B。
    fn encode_h264_sample(width: usize, height: usize) -> Vec<u8> {
        use openh264::encoder::Encoder;
        use openh264::formats::YUVBuffer;

        let mut encoder = Encoder::new().expect("encoder");
        let yuv = YUVBuffer::new(width, height);
        let bitstream = encoder.encode(&yuv).expect("encode");
        bitstream.to_vec()
    }

    fn split_annexb(bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut nals = Vec::new();
        let mut index = 0usize;
        let mut current_start = None;
        while index + 3 < bytes.len() {
            let is_start3 = bytes[index..].starts_with(&[0, 0, 1]);
            let is_start4 = bytes[index..].starts_with(&[0, 0, 0, 1]);
            if is_start4 || is_start3 {
                let code_len = if is_start4 { 4 } else { 3 };
                if let Some(start) = current_start {
                    nals.push(bytes[start..index].to_vec());
                }
                index += code_len;
                current_start = Some(index);
            } else {
                index += 1;
            }
        }
        if let Some(start) = current_start {
            nals.push(bytes[start..].to_vec());
        }
        nals
    }

    #[allow(clippy::similar_names)]
    fn build_mp4_from_h264(annexb: &[u8], width: u32, height: u32) -> Vec<u8> {
        let nals = split_annexb(annexb);
        let sps = nals.iter().find(|nal| nal[0] & 0x1f == 7).expect("SPS");
        let pps = nals.iter().find(|nal| nal[0] & 0x1f == 8).expect("PPS");
        let idr = nals
            .iter()
            .find(|nal| nal[0] & 0x1f == 5 || nal[0] & 0x1f == 1)
            .expect("frame NAL");
        // avcC
        let mut avcc_payload = vec![1, sps[1], sps[2], sps[3], 0xFF, 0xE0 | 1];
        avcc_payload.extend_from_slice(&u16::try_from(sps.len()).expect("sps").to_be_bytes());
        avcc_payload.extend_from_slice(sps);
        avcc_payload.push(1);
        avcc_payload.extend_from_slice(&u16::try_from(pps.len()).expect("pps").to_be_bytes());
        avcc_payload.extend_from_slice(pps);
        let avcc = mp4_box(b"avcC", &avcc_payload);

        // 样本：4 字节长度前缀 + NAL
        let mut sample = u32::try_from(idr.len())
            .expect("len")
            .to_be_bytes()
            .to_vec();
        sample.extend_from_slice(idr);

        // avc1 样本条目（payload 前 78 字节 + avcC）
        let mut avc1_payload = vec![0u8; 24];
        avc1_payload.extend_from_slice(&u16::try_from(width).expect("w").to_be_bytes());
        avc1_payload.extend_from_slice(&u16::try_from(height).expect("h").to_be_bytes());
        avc1_payload.extend_from_slice(&[0u8; 50]);
        avc1_payload.extend_from_slice(&avcc);
        let avc1 = mp4_box(b"avc1", &avc1_payload);

        let mut stsd_payload = full_box(&1u32.to_be_bytes());
        stsd_payload.extend_from_slice(&avc1);
        let stsd = mp4_box(b"stsd", &stsd_payload);

        let mut stts_payload = full_box(&1u32.to_be_bytes());
        stts_payload.extend_from_slice(&1u32.to_be_bytes()); // sample_count
        stts_payload.extend_from_slice(&1000u32.to_be_bytes()); // delta
        let stts = mp4_box(b"stts", &stts_payload);

        let mut stsc_payload = full_box(&1u32.to_be_bytes());
        stsc_payload.extend_from_slice(&1u32.to_be_bytes()); // first_chunk
        stsc_payload.extend_from_slice(&1u32.to_be_bytes()); // samples_per_chunk
        stsc_payload.extend_from_slice(&1u32.to_be_bytes()); // sample_desc_index
        let stsc = mp4_box(b"stsc", &stsc_payload);

        let mut stsz_payload = full_box(&0u32.to_be_bytes());
        stsz_payload.extend_from_slice(&1u32.to_be_bytes()); // sample_count
        stsz_payload.extend_from_slice(&u32::try_from(sample.len()).expect("size").to_be_bytes());
        let stsz = mp4_box(b"stsz", &stsz_payload);

        // 先估算 ftyp 与 mdat 头长度以写入 stco
        let ftyp = mp4_box(b"ftyp", b"isom\0\0\0\x00isom");
        let mdat_payload_offset = ftyp.len() + 8;
        let mut stco_payload = full_box(&1u32.to_be_bytes());
        stco_payload.extend_from_slice(
            &u32::try_from(mdat_payload_offset)
                .expect("offset")
                .to_be_bytes(),
        );
        let stco = mp4_box(b"stco", &stco_payload);

        let mut stbl_payload = Vec::new();
        stbl_payload.extend_from_slice(&stsd);
        stbl_payload.extend_from_slice(&stts);
        stbl_payload.extend_from_slice(&stsc);
        stbl_payload.extend_from_slice(&stsz);
        stbl_payload.extend_from_slice(&stco);
        let stbl = mp4_box(b"stbl", &stbl_payload);
        let minf = mp4_box(b"minf", &stbl);

        let mut mdhd_payload = full_box(&[0u8; 8]);
        mdhd_payload.extend_from_slice(&30000u32.to_be_bytes()); // timescale
        mdhd_payload.extend_from_slice(&1000u32.to_be_bytes()); // duration
        mdhd_payload.extend_from_slice(&[0u8; 4]);
        let mdhd = mp4_box(b"mdhd", &mdhd_payload);

        let mut hdlr_payload = full_box(&[0u8; 4]);
        hdlr_payload.extend_from_slice(b"vide");
        hdlr_payload.extend_from_slice(&[0u8; 13]);
        let hdlr = mp4_box(b"hdlr", &hdlr_payload);

        let mut mdia_payload = Vec::new();
        mdia_payload.extend_from_slice(&mdhd);
        mdia_payload.extend_from_slice(&hdlr);
        mdia_payload.extend_from_slice(&minf);
        let mdia = mp4_box(b"mdia", &mdia_payload);

        let mut tkhd_payload = vec![0u8; 76];
        tkhd_payload.extend_from_slice(&(width << 16).to_be_bytes());
        tkhd_payload.extend_from_slice(&(height << 16).to_be_bytes());
        let tkhd = mp4_box(b"tkhd", &tkhd_payload);

        let mut trak_payload = Vec::new();
        trak_payload.extend_from_slice(&tkhd);
        trak_payload.extend_from_slice(&mdia);
        let trak = mp4_box(b"trak", &trak_payload);
        let moov = mp4_box(b"moov", &trak);

        let mdat = mp4_box(b"mdat", &sample);
        let mut out = Vec::new();
        out.extend_from_slice(&ftyp);
        out.extend_from_slice(&mdat);
        out.extend_from_slice(&moov);
        out
    }

    #[test]
    fn extracts_cover_and_metadata_from_h264_mp4() {
        let annexb = encode_h264_sample(64, 48);
        let mp4 = build_mp4_from_h264(&annexb, 64, 48);
        let (jpeg, metadata) =
            extract_video_cover_and_metadata(&mp4).expect("extract cover and metadata");
        assert!(jpeg.starts_with(&[0xFF, 0xD8]), "JPEG 起始");
        assert!(jpeg.ends_with(&[0xFF, 0xD9]), "JPEG 结束");
        assert_eq!(
            crate::api::creator::image_dimensions(&jpeg),
            Some((64, 48)),
            "封面尺寸"
        );
        assert_eq!(metadata["video"]["format"], "AVC");
        assert_eq!(metadata["video"]["width"], 64);
        assert_eq!(metadata["video"]["height"], 48);
        assert_eq!(metadata["video"]["frame_rate"], 30.0);
        assert_eq!(metadata["video"]["duration"], 33);
        assert_eq!(metadata["video"]["rotation"], 0);
        assert_eq!(metadata["video"]["colour_primaries"], "BT.709");
        assert_eq!(metadata["video"]["bitrate"], Value::Null);
        assert_eq!(metadata["audio"]["format"], "AAC");
        assert_eq!(metadata["audio"]["channels"], 2);
        assert_eq!(metadata["audio"]["sampling_rate"], 48000);
        assert_eq!(metadata["audio"]["duration"], 33);
        let keys: Vec<&String> = metadata["video"]
            .as_object()
            .expect("video")
            .keys()
            .collect();
        assert_eq!(
            keys,
            vec![
                "bitrate",
                "colour_primaries",
                "duration",
                "format",
                "frame_rate",
                "height",
                "matrix_coefficients",
                "rotation",
                "transfer_characteristics",
                "width",
            ]
        );
    }

    #[test]
    fn video_metadata_zero_fps_uses_int_zero() {
        let metadata = video_metadata_json(0, 0.0, 100, 200);
        assert_eq!(metadata["video"]["frame_rate"], json!(0));
        assert!(metadata["video"]["frame_rate"].is_i64());
        let metadata = video_metadata_json(1234, 29.97, 100, 200);
        assert_eq!(metadata["video"]["frame_rate"], json!(29.97));
    }

    #[test]
    fn rejects_non_mp4_bytes() {
        let error = extract_video_cover_and_metadata(b"not a video").expect_err("error");
        assert!(error.contains("video decode failed"), "{error}");
    }
}
