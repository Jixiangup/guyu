use std::collections::HashMap;

use guyu_host::{Config, DEFAULT_API_KEY, DEFAULT_LISTEN_ADDR};

fn envs(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

fn stored(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    envs(pairs)
}

#[test]
fn defaults_bind_loopback_with_default_api_key() {
    let config = Config::from_envs(envs(&[])).expect("默认配置应有效");

    assert_eq!(config.listen_addr.to_string(), DEFAULT_LISTEN_ADDR);
    assert_eq!(config.listen_addr.to_string(), "127.0.0.1:5266");
    assert!(config.api_key.is_none());
    assert_eq!(config.effective_api_key(), DEFAULT_API_KEY);
    assert!(config.is_loopback());
    assert!(config.webhook_url.is_none() && config.webhook_secret.is_none());
}

#[test]
fn dev_watch_is_opt_in_and_parses_common_truthy_values() {
    let config = Config::from_envs(envs(&[])).expect("默认配置应有效");
    assert!(!config.dev_watch, "开发监听默认关闭");

    for value in ["1", "true", "TRUE"] {
        let config =
            Config::from_envs(envs(&[("GUYU_DEV_WATCH", value)])).expect("开发监听开关应可解析");
        assert!(config.dev_watch, "{value} 应开启开发监听");
    }
    for value in ["0", "false", "yes", ""] {
        let config =
            Config::from_envs(envs(&[("GUYU_DEV_WATCH", value)])).expect("非法取值按关闭处理");
        assert!(!config.dev_watch, "{value:?} 不应开启开发监听");
    }
}

#[test]
fn cleanup_published_local_is_opt_in_and_parses_common_truthy_values() {
    let config = Config::from_envs(envs(&[])).expect("默认配置应有效");
    assert!(!config.cleanup_published_local, "发布后清理默认关闭");

    for value in ["1", "true", "TRUE"] {
        let config = Config::from_envs(envs(&[("GUYU_CLEANUP_PUBLISHED_LOCAL", value)]))
            .expect("发布后清理开关应可解析");
        assert!(config.cleanup_published_local, "{value} 应开启发布后清理");
    }
    for value in ["0", "false", "yes", ""] {
        let config = Config::from_envs(envs(&[("GUYU_CLEANUP_PUBLISHED_LOCAL", value)]))
            .expect("非法取值按关闭处理");
        assert!(
            !config.cleanup_published_local,
            "{value:?} 不应开启发布后清理"
        );
    }
}

#[test]
fn empty_values_count_as_unset() {
    let config = Config::from_envs(envs(&[("GUYU_LISTEN_ADDR", ""), ("GUYU_API_KEY", "")]))
        .expect("空字符串应按未设置处理");

    assert_eq!(config.listen_addr.to_string(), DEFAULT_LISTEN_ADDR);
    assert!(config.api_key.is_none());
    assert_eq!(config.effective_api_key(), DEFAULT_API_KEY);
}

#[test]
fn listen_addr_is_read_and_validated() {
    let config =
        Config::from_envs(envs(&[("GUYU_LISTEN_ADDR", "0.0.0.0:9000")])).expect("合法地址");
    assert_eq!(config.listen_addr.port(), 9000);

    let error =
        Config::from_envs(envs(&[("GUYU_LISTEN_ADDR", "localhost")])).expect_err("缺端口应报错");
    let message = format!("{error:#}");
    assert!(message.contains("GUYU_LISTEN_ADDR=localhost"), "{message}");
}

#[test]
fn api_key_reads_env_and_falls_back_to_default() {
    let config =
        Config::from_envs(envs(&[("GUYU_API_KEY", "secret-key-1234567890")])).expect("有效");
    assert_eq!(config.effective_api_key(), "secret-key-1234567890");

    let config = Config::from_envs(envs(&[])).expect("有效");
    assert_eq!(config.effective_api_key(), DEFAULT_API_KEY);
}

#[test]
fn stored_config_overrides_dotenv_but_not_real_env() {
    // envs 模拟「.env 加载后的变量」（真实环境变量不会被 dotenv 覆盖，所以这里的
    // GUYU_API_KEY 已经是真实值），overrides 记录哪些变量加载 .env 前就存在。
    let mut config = Config::from_envs_with_overrides(
        envs(&[
            ("QUARK_COOKIE", "dotenv-cookie"),
            ("GUYU_API_KEY", "real-env-key"),
        ]),
        envs(&[("GUYU_API_KEY", "real-env-key")]),
    )
    .expect("有效");
    config
        .apply_stored(&stored(&[
            ("QUARK_COOKIE", "stored-cookie"),
            ("GUYU_API_KEY", "stored-key"),
        ]))
        .expect("合并成功");

    assert_eq!(
        config.envs.get("QUARK_COOKIE").map(String::as_str),
        Some("stored-cookie"),
        "设置页保存值应压过 .env"
    );
    assert_eq!(
        config.envs.get("GUYU_API_KEY").map(String::as_str),
        Some("real-env-key"),
        "真实环境变量优先级最高，不被设置页覆盖"
    );
    assert_eq!(config.effective_api_key(), "real-env-key");
}

#[test]
fn stored_config_empty_value_clears_the_key() {
    let mut config = Config::from_envs_with_overrides(
        envs(&[("QUARK_COOKIE", "dotenv-cookie")]),
        HashMap::new(),
    )
    .expect("有效");
    config
        .apply_stored(&stored(&[("QUARK_COOKIE", "")]))
        .expect("合并成功");
    assert!(
        !config.envs.contains_key("QUARK_COOKIE"),
        "空值应回到未配置"
    );
}

#[test]
fn stored_config_invalid_values_fail_at_startup() {
    let mut config = Config::from_envs(envs(&[])).expect("有效");
    let error = config
        .apply_stored(&stored(&[("GUYU_COMPLETE_LIMIT", "0")]))
        .expect_err("越界的保存值必须报错");
    assert!(error.to_string().contains("GUYU_COMPLETE_LIMIT"), "{error}");

    // webhook 成对校验在合并之后由启动流程做（与 serve 一致）。
    let mut config = Config::from_envs(envs(&[])).expect("有效");
    config
        .apply_stored(&stored(&[(
            "GUYU_WEBHOOK_URL",
            "https://hooks.example/guyu",
        )]))
        .expect("合并本身成功");
    let error = config
        .webhook_target()
        .expect_err("不成对的 webhook 必须报错");
    assert!(
        format!("{error:#}").contains("GUYU_WEBHOOK_URL"),
        "{error:#}"
    );
}

#[test]
fn webhook_needs_url_and_secret_together() {
    let both = Config::from_envs(envs(&[
        ("GUYU_WEBHOOK_URL", "https://hooks.example/guyu"),
        ("GUYU_WEBHOOK_SECRET", "a-very-long-secret-1234"),
    ]))
    .expect("有效");
    assert!(matches!(both.webhook_target(), Ok(Some(_))));

    let only_url = Config::from_envs(envs(&[("GUYU_WEBHOOK_URL", "https://hooks.example/guyu")]))
        .expect("有效");
    assert!(only_url.webhook_target().is_err());

    let only_secret =
        Config::from_envs(envs(&[("GUYU_WEBHOOK_SECRET", "a-very-long-secret-1234")]))
            .expect("有效");
    assert!(only_secret.webhook_target().is_err());
}

#[test]
fn complete_limit_defaults_to_ten_and_rejects_out_of_range_values() {
    assert_eq!(
        Config::from_envs(envs(&[]))
            .expect("默认配置")
            .complete_limit,
        10
    );
    assert_eq!(
        Config::from_envs(envs(&[("GUYU_COMPLETE_LIMIT", "25")]))
            .expect("合法值")
            .complete_limit,
        25
    );
    for bad in ["0", "101", "abc", "-1"] {
        let error = Config::from_envs(envs(&[("GUYU_COMPLETE_LIMIT", bad)]))
            .expect_err("越界或非数字应报错");
        assert!(
            error.to_string().contains("GUYU_COMPLETE_LIMIT"),
            "报错应点名变量：{error}"
        );
    }
}
