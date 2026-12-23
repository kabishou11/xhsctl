#!/opt/homebrew/opt/python@3.13/bin/python3.13
"""M0/M1：x-rap-param 的参考向量生成器（来源：xhshow，MIT）。

加载 _ref/xhshow 的 xrap 模块（其依赖仅标准库 + pycryptodome，后者安装在
本目录 pydeps/ 下），在全部随机量注入的前提下产出确定性向量，
供 Rust 移植做逐字节比对。双源验证说明见 docs/m0/aggregation-map.md。
"""
import json
import sys
import os

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "pydeps"))
sys.path.insert(0, os.environ.get(
    "XHSCTL_XHSHOW_SRC",
    os.path.join(HERE, "..", "..", "..", "_ref", "xhshow", "src"),
))

from xhshow.core import xrap  # noqa: E402
from xhshow.utils.hash import xxh32  # noqa: E402

vectors = {
    "generator": "xhsctl rap 参考向量（xhshow，MIT）",
    "xxh32": [],
    "block16": [],
    "session_key": [],
    "body_raw": [],
    "gzip": [],
    "full": [],
}

# ---------- xxh32 ----------
XXH_INPUTS = [
    b"",
    b"a",
    b"abcd",
    b"a" * 15,
    b"a" * 16,
    b"a" * 17,
    "小红书穿搭".encode("utf-8"),
    b"//edith.xiaohongshu.com/api/sns/web/v1/homefeed" + b'{"a":1}',
    bytes(range(64)),
]
for data in XXH_INPUTS:
    vectors["xxh32"].append({"input": data.hex(), "seed": 0, "output": xxh32(data)})
for seed in (1, 0x1234):
    vectors["xxh32"].append({
        "input": bytes(range(48)).hex(),
        "seed": seed,
        "output": xxh32(bytes(range(48)), seed),
    })

# ---------- encrypt_block16 ----------
BLOCKS = [
    bytes.fromhex("68ea78695e744b016d7a53a43a246167"),  # xhshow 已知对
    bytes(16),
    bytes.fromhex("00" * 15 + "01"),
    b"wapilabkmyv4wl46",
    b"h9w3tl5em3w4t67c",
    bytes.fromhex("ff" * 16),
    b"short",  # 右侧补零
]
for block in BLOCKS:
    vectors["block16"].append({
        "input": block.hex(),
        "output": xrap.encrypt_block16(block).hex(),
    })
vectors["session_key"].append({
    "input": "wapilabkmyv4wl46",
    "output": xrap._encrypt_session_key(b"wapilabkmyv4wl46").hex(),
})
vectors["session_key"].append({
    "input": "h9w3tl5em3w4t67c",
    "output": xrap._encrypt_session_key(b"h9w3tl5em3w4t67c").hex(),
})

# ---------- 三个全量注入用例（含 xhshow 自带的已知对） ----------
CASES = [
    {
        "label": "xhshow 已知对",
        "api": "//edith.xiaohongshu.com/api/sns/web/v1/homefeed",
        "data": '{"a":1}',
        "aes_key": "wapilabkmyv4wl46",
        "salt": "mdzz94",
        "inner_key": "h9w3tl5em3w4t67c",
        "timestamp_ms": 0x0000019EB07ACDB2,
        "gzip_mtime": 0x6A291532,
        "enc_time": 69,
        "nonce": 0xF95AD1C7,
        "mask": 0x65,
    },
    {
        "label": "搜索接口 + 中文 body",
        "api": "/api/sns/web/v2/search/notes",
        "data": {"keyword": "穿搭", "page": 1, "page_size": 20},
        "aes_key": "abcdefghij012345",
        "salt": "z9",
        "inner_key": "0123456789abcdef",
        "timestamp_ms": 1760000001234,
        "gzip_mtime": 1760000000 & 0xFFFFFFFF,
        "enc_time": 240,
        "nonce": 0x0D0C0B0A,
        "mask": 1,
    },
    {
        "label": "feed POST + 长盐",
        "api": "/api/sns/web/v1/feed",
        "data": '{"source_note_id":"64f0abc0000000001200a8b3","image_formats":["jpg","webp","avif"],"extra":{"need_body_topic":"1"},"xsec_source":"pc_feed","xsec_token":"AB0abc"}',
        "aes_key": "aaaaaaaaaaaaaaaa",
        "salt": "aaaa666",
        "inner_key": "bbbbbbbbbbbbbbbb",
        "timestamp_ms": 1,
        "gzip_mtime": 0,
        "enc_time": 60,
        "nonce": 0xFFFFFFFF,
        "mask": 255,
    },
]

for case in CASES:
    api = case["api"]
    data = case["data"]
    raw = xrap._build_body_structure(
        api,
        data,
        session_key=case["inner_key"],
        timestamp_ms=case["timestamp_ms"],
        nonce=case["nonce"],
        obfuscation_byte=case["mask"],
    )
    compressed = xrap._compress_body(raw, mtime=case["gzip_mtime"], level=6)
    value = xrap.x_rap_param(
        api,
        data,
        aes_key=case["aes_key"],
        random_string=case["salt"],
        inner_key=case["inner_key"],
        timestamp_ms=case["timestamp_ms"],
        gzip_mtime=case["gzip_mtime"],
        body_encry_time=case["enc_time"],
        body_rand32=case["nonce"],
        mask=case["mask"],
    )
    vectors["body_raw"].append({"label": case["label"], "output": raw.hex()})
    vectors["gzip"].append({
        "label": case["label"],
        "input": raw.hex(),
        "mtime": case["gzip_mtime"],
        "output": compressed.hex(),
    })
    vectors["full"].append({"label": case["label"], "input": case, "output": value})

out = os.path.join(HERE, "vectors", "rap_vectors.json")
os.makedirs(os.path.dirname(out), exist_ok=True)
with open(out, "w", encoding="utf-8") as handle:
    json.dump(vectors, handle, ensure_ascii=False, indent=1)
    handle.write("\n")
print(f"已写出 rap 向量 → {out}")
print(f"  xxh32={len(vectors['xxh32'])} block16={len(vectors['block16'])} "
      f"session_key={len(vectors['session_key'])} body_raw={len(vectors['body_raw'])} "
      f"gzip={len(vectors['gzip'])} full={len(vectors['full'])}")
