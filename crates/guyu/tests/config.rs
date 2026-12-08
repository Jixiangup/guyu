use std::collections::HashMap;

use guyu_host::Config;

fn envs(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

#[test]
fn defaults_bind_loopback_and_have_no_credentials() {
    let config = Config::from_envs(envs(&[])).expect("默认配置应有效");

    assert_eq!(config.listen_addr.to_string(), "127.0.0.1:8080");
    assert!(config.api_token.is_none());
    assert!(config.webhook_url.is_none() && config.webhook_secret.is_none());
}

#[test]
fn empty_values_count_as_unset() {
    let config = Config::from_envs(envs(&[("GUYU_LISTEN_ADDR", ""), ("GUYU_API_TOKEN", "")]))
        .expect("空字符串应按未设置处理");

    assert_eq!(config.listen_addr.to_string(), "127.0.0.1:8080");
    assert!(config.api_token.is_none());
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
fn serve_refuses_to_start_without_api_token() {
    let config = Config::from_envs(envs(&[])).expect("默认配置应有效");
    let error = config.require_api_token().expect_err("缺令牌必须报错");
    assert!(format!("{error:#}").contains("GUYU_API_TOKEN"));

    let config = Config::from_envs(envs(&[("GUYU_API_TOKEN", "secret-token")])).expect("有效");
    assert_eq!(config.require_api_token().ok(), Some("secret-token"));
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
