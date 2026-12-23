//! 真实账号只读冒烟（计划 §9；默认忽略，`XHSCTL_LIVE=1` 且已登录才执行）。
//!
//! 流程：user/me → 搜索 1 页 → 笔记详情 → 一级评论 1 页 → 用户信息 → 下载 1 张图。
//! 全程使用默认限流（1 rps / 突发 3 / 日预算 800）；一旦遇到 461/471 立即停止并写入
//! 风控状态文件（`~/.xhsctl/risk.json`），不重试、不绕过。

use serde_json::Value;

use xhsctl_core::api::{ApiError, PcApi, PcAuth, SearchNoteParams, no_water_img_url};
use xhsctl_core::download::download_media_to_dir;
use xhsctl_core::model::extract_xhscdn_urls;
use xhsctl_core::store::{RiskStore, SessionStore, app_dir};

fn handle_risk(err: &ApiError) -> bool {
    let ApiError::RiskVerify {
        status,
        verify_uuid,
        verify_type,
        ..
    } = err
    else {
        return false;
    };
    let mut state = RiskStore::default_location()
        .load()
        .ok()
        .flatten()
        .unwrap_or_default();
    state.record(
        *status,
        verify_uuid.clone(),
        verify_type.clone(),
        xhsctl_core::session::now_ms(),
    );
    let _ = RiskStore::default_location().save(&state);
    eprintln!("[风控] 触发 HTTP {status}，已写入 risk.json 并停止（不重试、不绕过）");
    true
}

#[tokio::test]
#[ignore = "真实账号只读冒烟：需要 XHSCTL_LIVE=1 与已登录会话"]
#[allow(clippy::too_many_lines)]
async fn live_read_only_smoke() {
    if std::env::var("XHSCTL_LIVE").as_deref() != Ok("1") {
        eprintln!("跳过：设置 XHSCTL_LIVE=1 才会执行真实账号冒烟");
        return;
    }
    let risk = RiskStore::default_location()
        .load()
        .ok()
        .flatten()
        .unwrap_or_default();
    if risk.active() {
        eprintln!("跳过：账户处于风控暂停状态；请先完成 App 人工验证并运行 xhsctl risk clear");
        return;
    }
    let store = SessionStore::default_location();
    let Some(saved) = store.load().expect("读取会话") else {
        eprintln!("跳过：本地没有已登录会话（先运行 xhsctl login）");
        return;
    };
    let mut auth = PcAuth::new(&saved.to_input()).expect("auth");
    if !saved.user_id.is_empty() {
        let _ = auth.set_user_id(&saved.user_id);
    }
    let mut api = PcApi::new(auth).expect("api");

    // 1) user/me
    match api.get_user_me().await {
        Ok(result) if result.success => eprintln!("[1/6] user/me 成功"),
        Ok(result) => panic!("user/me 返回 success=false: {}", result.msg),
        Err(error) if handle_risk(&error) => return,
        Err(error) => panic!("user/me 失败: {error}"),
    }

    // 2) 搜索 1 页
    let params = SearchNoteParams::new("咖啡");
    let search = match api.search_note(&params).await {
        Ok(result) => result,
        Err(error) if handle_risk(&error) => return,
        Err(error) => panic!("搜索失败: {error}"),
    };
    assert!(search.success, "搜索返回 success=false: {}", search.msg);
    let items = search
        .data()
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    eprintln!("[2/6] 搜索成功，返回 {} 条", items.len());
    let Some(item) = items.first() else {
        eprintln!("搜索结果为空，结束冒烟");
        return;
    };
    let card = item.get("note_card").unwrap_or(item);
    let note_id = item
        .get("id")
        .and_then(Value::as_str)
        .or_else(|| card.get("note_id").and_then(Value::as_str))
        .unwrap_or_default()
        .to_owned();
    let xsec_token = item
        .get("xsec_token")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if note_id.is_empty() {
        eprintln!("搜索结果缺少 note_id，跳过详情/评论/下载");
        return;
    }

    // 3) 笔记详情
    let detail = match api.get_note_info(&note_id, &xsec_token, "pc_search").await {
        Ok(result) => result,
        Err(error) if handle_risk(&error) => return,
        Err(error) => panic!("笔记详情失败: {error}"),
    };
    assert!(detail.success, "笔记详情返回 success=false: {}", detail.msg);
    eprintln!("[3/6] 笔记详情成功");

    // 4) 一级评论 1 页
    match api.get_note_out_comment(&note_id, "", &xsec_token).await {
        Ok(result) if result.success => eprintln!("[4/6] 评论首页成功"),
        Ok(result) => eprintln!("[4/6] 评论返回 success=false: {}", result.msg),
        Err(error) if handle_risk(&error) => return,
        Err(error) => panic!("评论失败: {error}"),
    }

    // 5) 用户信息
    if saved.user_id.is_empty() {
        eprintln!("[5/6] 会话缺少 user_id，跳过用户信息");
    } else {
        match api.get_user_info(&saved.user_id).await {
            Ok(result) if result.success => eprintln!("[5/6] 用户信息成功"),
            Ok(result) => eprintln!("[5/6] 用户信息返回 success=false: {}", result.msg),
            Err(error) if handle_risk(&error) => return,
            Err(error) => panic!("用户信息失败: {error}"),
        }
    }

    // 6) 下载 1 张图
    let urls = extract_xhscdn_urls(detail.data());
    let Some(image_url) = urls
        .iter()
        .find(|url| !url.contains(".mp4"))
        .map(|url| no_water_img_url(url))
    else {
        eprintln!("[6/6] 笔记没有可下载图片，跳过下载");
        return;
    };
    let out_dir = app_dir().join("live-smoke-download");
    let saved_files = download_media_to_dir(&[image_url], &out_dir)
        .await
        .expect("下载失败");
    eprintln!(
        "[6/6] 下载成功：{} 个文件 → {}",
        saved_files.len(),
        out_dir.display()
    );
}
