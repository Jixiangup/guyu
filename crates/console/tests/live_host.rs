//! 真实宿主联调：验证点播走的接口契约，默认跳过。
//!
//! 需要先起一个宿主并设置两个环境变量：
//!
//! ```sh
//! GUYU_API_KEY=local-demo-key-1234 GUYU_LISTEN_ADDR=127.0.0.1:5399 cargo run -p guyu
//! GUYU_STUDIO_TEST_SERVER=http://127.0.0.1:5399 \
//! GUYU_STUDIO_TEST_KEY=local-demo-key-1234 \
//! cargo test -p console --test live_host -- --nocapture
//! ```
//!
//! 不用 `#[gpui_kit::test]`：它的调度器禁止阻塞，而这里要等真实网络往返。

#![cfg(not(target_arch = "wasm32"))]

/// 创建草稿并开始，覆盖「点播」用到的两个接口。
#[test]
fn create_and_start_task_against_a_live_host() {
    let Ok(server) = std::env::var("GUYU_STUDIO_TEST_SERVER") else {
        return;
    };
    let key =
        std::env::var("GUYU_STUDIO_TEST_KEY").unwrap_or_else(|_| "local-demo-key-1234".to_owned());

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("测试运行时应能创建");

    runtime.block_on(async move {
        let client = guyu_client::Client::new(&server, &key).expect("客户端应能构造");
        let request = guyu_api::CreateTaskRequest {
            media_id: None,
            title: "联调点播".to_owned(),
            kind: Some(guyu_api::MediaKind::Series),
            episodes: vec![1, 2, 3],
            season: Some(1),
            decision_strategy: None,
            share_url: None,
            decision_params: None,
            force: false,
        };

        let created = client
            .create_task(&request, Some("studio-live-test-1"))
            .await
            .expect("宿主应接受创建草稿");
        assert_eq!(created.title, "联调点播");
        assert_eq!(created.episodes, vec![1, 2, 3]);

        let started = client.start_task(&created.id).await.expect("草稿应能开始");
        assert_ne!(
            started.status,
            guyu_api::RunStatus::Draft,
            "开始后不应还是草稿"
        );
    });
}
