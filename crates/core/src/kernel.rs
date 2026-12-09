//! 调度契约。未发布，直接替换现有的八阶段流水线和一集一个任务，不另起 ABI 版本。
//!
//! 宿主按 [`Profile`] 调用扩展。本模块定义方案、能力和任务状态契约。

use std::{collections::BTreeMap, fmt};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::organizer::format_episode_ranges;
use crate::types::{RunStatus, ScheduleStatus};

/// 宿主和扩展共同的 ABI 标识。项目未发布，破坏性修改不升这个字符串。
pub const ABI: &str = "guyu:abi@0.1.0";

pub const CAP_HTTP_FETCH: &str = "http.fetch";
pub const CAP_FS_STAGE_READ: &str = "fs.stage.read";
pub const CAP_FS_STAGE_WRITE: &str = "fs.stage.write";
pub const CAP_FS_STAGE_DOWNLOAD: &str = "fs.stage.download";
pub const CAP_FS_STAGE_UPLOAD: &str = "fs.stage.upload";
pub const CAP_FS_LIBRARY_READ: &str = "fs.library.read";
pub const CAP_FS_LIBRARY_WRITE: &str = "fs.library.write";
pub const CAP_KV_SELF: &str = "kv.self";

const CAPABILITIES: &[&str] = &[
    CAP_HTTP_FETCH,
    CAP_FS_STAGE_READ,
    CAP_FS_STAGE_WRITE,
    CAP_FS_STAGE_DOWNLOAD,
    CAP_FS_STAGE_UPLOAD,
    CAP_FS_LIBRARY_READ,
    CAP_FS_LIBRARY_WRITE,
    CAP_KV_SELF,
];

/// 扩展之间交接的产物种类。格式名（`produces` / `accepts`）另计，不在这里。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ArtifactKind {
    Query,
    Candidates,
    Choice,
    RemoteFiles,
    LocalFiles,
    LibraryFiles,
    Indexed,
}

impl ArtifactKind {
    /// 判断宿主能否直接交接产物，或先将本机文件整理为媒体库文件。
    pub fn can_feed(self, input: Self) -> bool {
        self == input || (self, input) == (Self::LocalFiles, Self::LibraryFiles)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ArtifactKind::Query => "query",
            ArtifactKind::Candidates => "candidates",
            ArtifactKind::Choice => "choice",
            ArtifactKind::RemoteFiles => "remote-files",
            ArtifactKind::LocalFiles => "local-files",
            ArtifactKind::LibraryFiles => "library-files",
            ArtifactKind::Indexed => "indexed",
        }
    }
}

/// 扩展可以向宿主要的机器事实。值只有一份，不写进扩展自己的配置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HostFact {
    /// 媒体库根目录，Jellyfin 扫描的那个目录。
    LibraryRoot,
    /// 暂存目录，放还没下完、还没改名的文件。
    StagingDir,
}

impl HostFact {
    fn as_str(self) -> &'static str {
        match self {
            HostFact::LibraryRoot => "library-root",
            HostFact::StagingDir => "staging-dir",
        }
    }
}

/// 配置项的值类型。`secret` 不允许默认值，读回控制台时不返回原文。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigValueType {
    String,
    Secret,
    Number,
    Bool,
    Url,
    Enum,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigOption {
    pub value: String,
    pub label: String,
}

/// 扩展声明的一个配置项。展示字段只给控制台，不会传给扩展。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigField {
    pub key: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(rename = "type")]
    pub value_type: ConfigValueType,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<ConfigOption>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multiline: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
}

/// 扩展申请的一项能力。`hosts` 只对 `http.fetch` 有意义，用户只能在这个范围内收窄。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityRequest {
    pub id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
}

/// 用户对一项能力的批准。批准记录存在宿主，不在扩展包里。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub granted: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionAction {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ConsoleDecl {
    /// 为真时，控制台在侧栏提供该扩展的配置和操作入口。
    #[serde(default)]
    pub page: bool,
}

/// 一个扩展的声明。配置的形状在这里，值存在宿主，按扩展 `name` 取出。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionDeclaration {
    pub name: String,
    pub label: String,
    pub abi: String,
    pub input: ArtifactKind,
    pub output: ArtifactKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub produces: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accepts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<HostFact>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<CapabilityRequest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub config: Vec<ConfigField>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ExtensionAction>,
    #[serde(default, skip_serializing_if = "ConsoleDecl::is_empty")]
    pub console: ConsoleDecl,
}

impl ConsoleDecl {
    fn is_empty(&self) -> bool {
        !self.page
    }
}

impl ExtensionDeclaration {
    /// 解析并检查 manifest。未知字段、秘密字段的默认值、对不上的类型都会失败。
    pub fn parse(yaml: &str) -> Result<Self, ManifestError> {
        let manifest: Self = serde_yaml::from_str(yaml)
            .map_err(|error| ManifestError::new(format!("manifest 解析失败:{error}")))?;
        manifest.check()?;
        Ok(manifest)
    }

    pub fn check(&self) -> Result<(), ManifestError> {
        require_token(&self.name, "扩展名")?;
        require_text(&self.label, "扩展 label")?;
        if self.abi != ABI {
            return Err(ManifestError::new(format!(
                "扩展 {} 的 abi 必须是 {ABI}",
                self.name
            )));
        }
        require_unique(
            self.needs
                .iter()
                .copied()
                .map(HostFact::as_str)
                .map(str::to_string)
                .collect(),
            "needs",
        )?;
        self.check_capabilities()?;
        self.check_config()?;
        self.check_actions()?;
        if self.output == ArtifactKind::RemoteFiles
            && self.produces.as_deref().is_none_or(str::is_empty)
        {
            return Err(ManifestError::new(format!(
                "扩展 {} 产出 remote-files，必须声明 produces",
                self.name
            )));
        }
        if self.input == ArtifactKind::RemoteFiles && self.accepts.is_empty() {
            return Err(ManifestError::new(format!(
                "扩展 {} 接收 remote-files，必须声明 accepts",
                self.name
            )));
        }
        Ok(())
    }

    fn check_capabilities(&self) -> Result<(), ManifestError> {
        let mut seen = Vec::new();
        for capability in &self.capabilities {
            if !CAPABILITIES.contains(&capability.id.as_str()) {
                return Err(ManifestError::new(format!(
                    "扩展 {} 申请了未知能力 {}",
                    self.name, capability.id
                )));
            }
            if seen.contains(&capability.id) {
                return Err(ManifestError::new(format!(
                    "扩展 {} 重复申请了 {}",
                    self.name, capability.id
                )));
            }
            seen.push(capability.id.clone());
            if capability.id == CAP_HTTP_FETCH
                && capability.hosts.is_empty()
                && !self
                    .config
                    .iter()
                    .any(|field| field.value_type == ConfigValueType::Url)
            {
                return Err(ManifestError::new(format!(
                    "扩展 {} 的 http.fetch 必须写出允许的域名",
                    self.name
                )));
            }
            if capability.id != CAP_HTTP_FETCH && !capability.hosts.is_empty() {
                return Err(ManifestError::new(format!(
                    "扩展 {} 的 {} 不能带域名",
                    self.name, capability.id
                )));
            }
        }
        Ok(())
    }

    fn check_config(&self) -> Result<(), ManifestError> {
        let mut seen = Vec::new();
        for field in &self.config {
            require_token(&field.key, "配置 key")?;
            require_text(&field.label, "配置 label")?;
            if seen.contains(&field.key) {
                return Err(ManifestError::new(format!(
                    "扩展 {} 的配置项 {} 重复",
                    self.name, field.key
                )));
            }
            seen.push(field.key.clone());
            field.check(&self.name)?;
        }
        Ok(())
    }

    fn check_actions(&self) -> Result<(), ManifestError> {
        let mut seen = Vec::new();
        for action in &self.actions {
            require_token(&action.id, "动作 id")?;
            require_text(&action.label, "动作 label")?;
            if seen.contains(&action.id) {
                return Err(ManifestError::new(format!(
                    "扩展 {} 的动作 {} 重复",
                    self.name, action.id
                )));
            }
            seen.push(action.id.clone());
        }
        Ok(())
    }
}

impl ConfigField {
    fn check(&self, extension: &str) -> Result<(), ManifestError> {
        if self.value_type == ConfigValueType::Secret && self.default.is_some() {
            return Err(ManifestError::new(format!(
                "扩展 {extension} 的 {} 是 secret，不能有默认值",
                self.key
            )));
        }
        if self.multiline
            && !matches!(
                self.value_type,
                ConfigValueType::String | ConfigValueType::Secret
            )
        {
            return Err(ManifestError::new(format!(
                "扩展 {extension} 的 {} 不是文本，不能 multiline",
                self.key
            )));
        }
        if self.min.is_some() || self.max.is_some() {
            if self.value_type != ConfigValueType::Number {
                return Err(ManifestError::new(format!(
                    "扩展 {extension} 的 {} 不是数字，不能写 min/max",
                    self.key
                )));
            }
            if self
                .min
                .is_some_and(|min| self.max.is_some_and(|max| min > max))
            {
                return Err(ManifestError::new(format!(
                    "扩展 {extension} 的 {} 最小值大于最大值",
                    self.key
                )));
            }
        }
        if let Some(pattern) = &self.pattern {
            if !matches!(
                self.value_type,
                ConfigValueType::String | ConfigValueType::Secret | ConfigValueType::Url
            ) {
                return Err(ManifestError::new(format!(
                    "扩展 {extension} 的 {} 不能写 pattern",
                    self.key
                )));
            }
            regex::Regex::new(pattern).map_err(|error| {
                ManifestError::new(format!(
                    "扩展 {extension} 的 {} pattern 无效:{error}",
                    self.key
                ))
            })?;
        }
        match self.value_type {
            ConfigValueType::Enum if self.options.is_empty() => {
                return Err(ManifestError::new(format!(
                    "扩展 {extension} 的 {} 是 enum，必须有 options",
                    self.key
                )));
            }
            ConfigValueType::Enum => {
                let mut values = Vec::new();
                for option in &self.options {
                    require_token(&option.value, "选项 value")?;
                    require_text(&option.label, "选项 label")?;
                    if values.contains(&option.value) {
                        return Err(ManifestError::new(format!(
                            "扩展 {extension} 的 {} 选项 {} 重复",
                            self.key, option.value
                        )));
                    }
                    values.push(option.value.clone());
                }
            }
            _ if !self.options.is_empty() => {
                return Err(ManifestError::new(format!(
                    "扩展 {extension} 的 {} 不是 enum，不能写 options",
                    self.key
                )));
            }
            _ => {}
        }
        if let Some(default) = &self.default {
            self.matches(default).map_err(|error| {
                ManifestError::new(format!(
                    "扩展 {extension} 的 {} 默认值{}",
                    self.key, error.message
                ))
            })?;
        }
        Ok(())
    }

    /// 校验用户提供的单项配置值，不应用默认值。
    pub fn matches(&self, value: &Value) -> Result<(), ConfigError> {
        match self.value_type {
            ConfigValueType::String | ConfigValueType::Secret => match value {
                Value::String(text) if !text.is_empty() => {
                    self.matches_pattern(text)?;
                    Ok(())
                }
                _ => Err(ConfigError::new(format!("{} 必须是非空字符串", self.key))),
            },
            ConfigValueType::Url => match value {
                Value::String(text) if is_http_url(text) => {
                    self.matches_pattern(text)?;
                    Ok(())
                }
                _ => Err(ConfigError::new(format!(
                    "{} 必须是 http 或 https 地址",
                    self.key
                ))),
            },
            ConfigValueType::Number => {
                let Some(number) = value.as_f64() else {
                    return Err(ConfigError::new(format!("{} 必须是数字", self.key)));
                };
                if self.min.is_some_and(|min| number < min)
                    || self.max.is_some_and(|max| number > max)
                {
                    return Err(ConfigError::new(format!("{} 超出范围", self.key)));
                }
                Ok(())
            }
            ConfigValueType::Bool => {
                if value.as_bool().is_some() {
                    Ok(())
                } else {
                    Err(ConfigError::new(format!("{} 必须是布尔值", self.key)))
                }
            }
            ConfigValueType::Enum => match value {
                Value::String(text) if self.options.iter().any(|option| option.value == *text) => {
                    Ok(())
                }
                _ => Err(ConfigError::new(format!("{} 不在可选项里", self.key))),
            },
        }
    }

    fn matches_pattern(&self, text: &str) -> Result<(), ConfigError> {
        let Some(pattern) = &self.pattern else {
            return Ok(());
        };
        let regex = regex::Regex::new(pattern)
            .map_err(|error| ConfigError::new(format!("{} pattern 无效:{error}", self.key)))?;
        if regex.is_match(text) {
            Ok(())
        } else {
            Err(ConfigError::new(format!("{} 格式不对", self.key)))
        }
    }
}

/// 补上默认值并按声明校验。返回的对象只含值，不含 label、placeholder。
pub fn resolve_config(
    fields: &[ConfigField],
    values: &Map<String, Value>,
) -> Result<Map<String, Value>, ConfigError> {
    let mut resolved = Map::new();
    for field in fields {
        let value = values
            .get(&field.key)
            .cloned()
            .or_else(|| field.default.clone());
        match value {
            Some(Value::Null) | None if field.required => {
                return Err(ConfigError::new(format!("缺少 {}", field.key)));
            }
            Some(Value::Null) | None => {}
            Some(value) => {
                field.matches(&value)?;
                resolved.insert(field.key.clone(), value);
            }
        }
    }
    for key in values.keys() {
        if !fields.iter().any(|field| field.key == *key) {
            return Err(ConfigError::new(format!("未知配置项 {key}")));
        }
    }
    Ok(resolved)
}

/// 调用扩展前核对一次能力。`host` 只在 `http.fetch` 时传入。
pub fn authorize(
    declared: &[CapabilityRequest],
    grants: &BTreeMap<String, Grant>,
    capability_id: &str,
    host: Option<&str>,
) -> Result<(), AuthorizeError> {
    let Some(request) = declared.iter().find(|item| item.id == capability_id) else {
        return Err(AuthorizeError::Undeclared {
            capability: capability_id.to_string(),
        });
    };
    let Some(grant) = grants.get(capability_id) else {
        return Err(AuthorizeError::NotGranted {
            capability: capability_id.to_string(),
        });
    };
    if !grant.granted {
        return Err(AuthorizeError::NotGranted {
            capability: capability_id.to_string(),
        });
    }
    validate_grant(request, grant)?;
    if capability_id != CAP_HTTP_FETCH {
        if host.is_some() {
            return Err(AuthorizeError::UnexpectedHost {
                capability: capability_id.to_string(),
            });
        }
        return Ok(());
    }
    let Some(host) = host else {
        return Err(AuthorizeError::MissingHost {
            capability: capability_id.to_string(),
        });
    };
    if !grant
        .hosts
        .iter()
        .any(|allowed| host_matches(host, allowed))
    {
        return Err(AuthorizeError::HostDenied {
            capability: capability_id.to_string(),
            host: host.to_string(),
        });
    }
    Ok(())
}

/// 保存批准时调用。批准的域名必须落在申请范围内，不能放宽。
pub fn validate_grant(request: &CapabilityRequest, grant: &Grant) -> Result<(), AuthorizeError> {
    if request.id != CAP_HTTP_FETCH {
        if !grant.hosts.is_empty() {
            return Err(AuthorizeError::UnexpectedHost {
                capability: request.id.clone(),
            });
        }
        return Ok(());
    }
    if grant.granted && grant.hosts.is_empty() {
        return Err(AuthorizeError::EmptyScope {
            capability: request.id.clone(),
        });
    }
    for host in &grant.hosts {
        if !request
            .hosts
            .iter()
            .any(|allowed| host_matches(host, allowed))
        {
            return Err(AuthorizeError::BeyondRequest {
                capability: request.id.clone(),
                host: host.clone(),
            });
        }
    }
    Ok(())
}

fn host_matches(host: &str, allowed: &str) -> bool {
    host == allowed || host.ends_with(&format!(".{allowed}"))
}

fn is_http_url(text: &str) -> bool {
    url::Url::parse(text).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

/// 方案里的一步。字符串是单个扩展，`merge` 把多个吃同一输入的扩展合成一份产出。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ProfileStep {
    Extension(String),
    Merge { merge: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub name: String,
    pub steps: Vec<ProfileStep>,
}

impl Profile {
    pub fn parse(yaml: &str) -> Result<Self, ProfileError> {
        let profile: Self = serde_yaml::from_str(yaml)
            .map_err(|error| ProfileError::new(format!("方案解析失败:{error}")))?;
        if profile.name.trim().is_empty() {
            return Err(ProfileError::new("方案名不能为空"));
        }
        if profile.steps.is_empty() {
            return Err(ProfileError::new(format!(
                "方案「{}」没有步骤",
                profile.name
            )));
        }
        for step in &profile.steps {
            if let ProfileStep::Merge { merge } = step {
                if merge.len() < 2 {
                    return Err(ProfileError::new(format!(
                        "方案「{}」的 merge 至少要两个扩展",
                        profile.name
                    )));
                }
                let mut seen = Vec::new();
                for extension in merge {
                    if seen.contains(extension) {
                        return Err(ProfileError::new(format!(
                            "方案「{}」的 merge 重复包含 {extension}",
                            profile.name
                        )));
                    }
                    seen.push(extension.clone());
                }
            }
        }
        Ok(profile)
    }

    /// 对照已安装扩展检查产物能不能接上。保存方案时调用，不等任务跑起来。
    pub fn check(
        &self,
        extensions: &BTreeMap<String, ExtensionDeclaration>,
    ) -> Result<(), ProfileError> {
        let mut ports = Vec::with_capacity(self.steps.len());
        for step in &self.steps {
            ports.push(step_port(&self.name, step, extensions)?);
        }
        let first = ports
            .first()
            .ok_or_else(|| ProfileError::new(format!("方案「{}」没有步骤", self.name)))?;
        if !matches!(first.input, ArtifactKind::Query | ArtifactKind::Candidates) {
            return Err(ProfileError::new(format!(
                "方案「{}」必须从 query 或直链生成的 candidates 开始，{} 要的是 {}",
                self.name,
                first.label,
                first.input.as_str()
            )));
        }
        for pair in ports.windows(2) {
            connect(&self.name, &pair[0], &pair[1])?;
        }
        Ok(())
    }
}

struct Port {
    label: String,
    input: ArtifactKind,
    output: ArtifactKind,
    produces: Option<String>,
    accepts: Vec<String>,
}

fn step_port(
    profile: &str,
    step: &ProfileStep,
    extensions: &BTreeMap<String, ExtensionDeclaration>,
) -> Result<Port, ProfileError> {
    match step {
        ProfileStep::Extension(name) => {
            let extension = extensions.get(name).ok_or_else(|| {
                ProfileError::new(format!("方案「{profile}」引用了未安装的扩展 {name}"))
            })?;
            Ok(port_of(extension))
        }
        ProfileStep::Merge { merge } => {
            let members = merge
                .iter()
                .map(|name| {
                    extensions.get(name).ok_or_else(|| {
                        ProfileError::new(format!("方案「{profile}」引用了未安装的扩展 {name}"))
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            let Some(first_extension) = members.first() else {
                return Err(ProfileError::new(format!(
                    "方案「{profile}」的 merge 至少要两个扩展"
                )));
            };
            let first = port_of(first_extension);
            for extension in members.iter().skip(1) {
                let port = port_of(extension);
                if port.input != first.input
                    || port.output != first.output
                    || port.produces != first.produces
                    || port.accepts != first.accepts
                {
                    return Err(ProfileError::new(format!(
                        "方案「{profile}」里 {} 和 {} 吃的或吐的不一样，不能 merge",
                        first.label, port.label
                    )));
                }
            }
            Ok(Port {
                label: format!("merge({})", merge.join("、")),
                ..first
            })
        }
    }
}

fn port_of(extension: &ExtensionDeclaration) -> Port {
    Port {
        label: extension.name.clone(),
        input: extension.input,
        output: extension.output,
        produces: extension.produces.clone(),
        accepts: extension.accepts.clone(),
    }
}

fn connect(profile: &str, prev: &Port, next: &Port) -> Result<(), ProfileError> {
    if !prev.output.can_feed(next.input) {
        return Err(ProfileError::new(format!(
            "方案「{profile}」里 {} 产出 {}，{} 要的是 {}",
            prev.label,
            prev.output.as_str(),
            next.label,
            next.input.as_str()
        )));
    }
    if prev.output == ArtifactKind::RemoteFiles {
        let Some(tag) = prev.produces.as_deref().filter(|tag| !tag.is_empty()) else {
            return Err(ProfileError::new(format!(
                "方案「{profile}」里 {} 产出 remote-files，但没有声明 produces",
                prev.label
            )));
        };
        if next.accepts.is_empty() {
            return Err(ProfileError::new(format!(
                "方案「{profile}」里 {} 接收 remote-files，但没有声明 accepts",
                next.label
            )));
        }
        if !next.accepts.iter().any(|accepted| accepted == tag) {
            return Err(ProfileError::new(format!(
                "方案「{profile}」里 {} 产出 remote-files（{tag}），{} 只接受 {}",
                prev.label,
                next.label,
                next.accepts.join("、")
            )));
        }
        return Ok(());
    }
    match (prev.produces.as_deref(), next.accepts.as_slice()) {
        (None, []) => Ok(()),
        (None, _) => Err(ProfileError::new(format!(
            "方案「{profile}」里 {} 声明了 accepts，但 {} 没有 produces",
            next.label, prev.label
        ))),
        (Some(tag), []) => Err(ProfileError::new(format!(
            "方案「{profile}」里 {} 声明了 produces（{tag}），但 {} 没有 accepts",
            prev.label, next.label
        ))),
        (Some(tag), accepts) if accepts.iter().any(|accepted| accepted == tag) => Ok(()),
        (Some(tag), accepts) => Err(ProfileError::new(format!(
            "方案「{profile}」里 {} 产出 {}（{tag}），{} 只接受 {}",
            prev.label,
            prev.output.as_str(),
            next.label,
            accepts.join("、")
        ))),
    }
}

/// 扩展一步的结果。`done` 只表示产出了声明的那种产物，不带额外业务对象。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepResult {
    Done,
    Skip,
    Park,
    Failed { message: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemStatus {
    Pending,
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpisodeItem {
    pub episode: u32,
    pub status: ItemStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskStepView {
    pub extension: String,
    pub label: String,
    pub index: u32,
    pub total: u32,
}

/// 客户端看到的任务。续跑用的文件号和路径不在这里。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDocument {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub episodes: Vec<u32>,
    pub kind: crate::MediaKind,
    pub profile: String,
    pub status: RunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<TaskStepView>,
    pub progress: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<EpisodeItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// 合并多个决策。有人要等用户就停下；否则用第一个选中的候选；全都拒绝才算拒绝。
pub fn merge_decisions(decisions: &[crate::Decision]) -> crate::Decision {
    if decisions
        .iter()
        .any(|decision| matches!(decision, crate::Decision::AwaitUser))
    {
        return crate::Decision::AwaitUser;
    }
    if let Some(crate::Decision::Pick(id)) = decisions
        .iter()
        .find(|decision| matches!(decision, crate::Decision::Pick(_)))
    {
        return crate::Decision::Pick(id.clone());
    }
    let reasons: Vec<&str> = decisions
        .iter()
        .filter_map(|decision| match decision {
            crate::Decision::RejectAll(reason) => Some(reason.as_str()),
            crate::Decision::Pick(_) | crate::Decision::AwaitUser => None,
        })
        .collect();
    if reasons.is_empty() {
        return crate::Decision::RejectAll("没有决策结果".into());
    }
    crate::Decision::RejectAll(reasons.join("；"))
}

/// 已结束的任务若同时有完成集和失败集，显示为 [`RunStatus::Partial`]。
/// 活跃和已取消任务直接显示调度状态。
pub fn run_status(schedule: ScheduleStatus, items: &[EpisodeItem]) -> RunStatus {
    if matches!(schedule, ScheduleStatus::Done | ScheduleStatus::Failed)
        && items.iter().any(|item| item.status == ItemStatus::Done)
        && items.iter().any(|item| item.status == ItemStatus::Failed)
    {
        return RunStatus::Partial;
    }
    RunStatus::from(schedule)
}

/// 按每一集的状态归纳整个任务。没有分集条目时返回 [`RunStatus::Queued`]，电影不要用它判断结束。
pub fn summarize_items(items: &[EpisodeItem]) -> RunStatus {
    if items.is_empty() {
        return RunStatus::Queued;
    }
    let mut pending = false;
    let mut running = false;
    let mut done = false;
    let mut failed = false;
    for item in items {
        match item.status {
            ItemStatus::Pending => pending = true,
            ItemStatus::Running => running = true,
            ItemStatus::Done => done = true,
            ItemStatus::Failed => failed = true,
        }
    }
    if running || (pending && (done || failed)) {
        return RunStatus::Running;
    }
    if pending {
        return RunStatus::Queued;
    }
    match (done, failed) {
        (true, true) => RunStatus::Partial,
        (true, false) => RunStatus::Done,
        (false, true) => RunStatus::Failed,
        (false, false) => RunStatus::Queued,
    }
}

pub fn failed_episodes(items: &[EpisodeItem]) -> Vec<u32> {
    let mut episodes: Vec<u32> = items
        .iter()
        .filter(|item| item.status == ItemStatus::Failed)
        .map(|item| item.episode)
        .collect();
    episodes.sort_unstable();
    episodes.dedup();
    episodes
}

/// 给任务 `message` 用的一句摘要，例如「4 集完成，第 3 集失败」。具体原因仍在每一集的 `error`。
pub fn partial_message(items: &[EpisodeItem]) -> String {
    let done = items
        .iter()
        .filter(|item| item.status == ItemStatus::Done)
        .count();
    let failed = failed_episodes(items);
    match (done, failed.is_empty()) {
        (0, true) => String::new(),
        (done, true) => format!("{done} 集完成"),
        (0, false) => format!("第 {} 集失败", format_episode_ranges(&failed)),
        (done, false) => format!(
            "{done} 集完成，第 {} 集失败",
            format_episode_ranges(&failed)
        ),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestError {
    message: String,
}

impl ManifestError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ManifestError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    message: String,
}

impl ConfigError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ConfigError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileError {
    message: String,
}

impl ProfileError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ProfileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ProfileError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthorizeError {
    Undeclared { capability: String },
    NotGranted { capability: String },
    EmptyScope { capability: String },
    HostDenied { capability: String, host: String },
    BeyondRequest { capability: String, host: String },
    UnexpectedHost { capability: String },
    MissingHost { capability: String },
}

impl fmt::Display for AuthorizeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AuthorizeError::Undeclared { capability } => {
                write!(formatter, "未申请 {capability}")
            }
            AuthorizeError::NotGranted { capability } => {
                write!(formatter, "未批准 {capability}")
            }
            AuthorizeError::EmptyScope { capability } => {
                write!(formatter, "{capability} 的批准范围为空")
            }
            AuthorizeError::HostDenied { capability, host } => {
                write!(formatter, "{capability} 不允许访问 {host}")
            }
            AuthorizeError::BeyondRequest { capability, host } => {
                write!(formatter, "{capability} 的批准包含了未申请的 {host}")
            }
            AuthorizeError::UnexpectedHost { capability } => {
                write!(formatter, "{capability} 不按域名限制")
            }
            AuthorizeError::MissingHost { capability } => {
                write!(formatter, "{capability} 必须给出域名")
            }
        }
    }
}

impl std::error::Error for AuthorizeError {}

fn require_token(value: &str, name: &str) -> Result<(), ManifestError> {
    if value.trim().is_empty() || value.contains(char::is_whitespace) {
        Err(ManifestError::new(format!("{name} 不能为空或包含空白")))
    } else {
        Ok(())
    }
}

fn require_text(value: &str, name: &str) -> Result<(), ManifestError> {
    if value.trim().is_empty() {
        Err(ManifestError::new(format!("{name} 不能为空")))
    } else {
        Ok(())
    }
}

fn require_unique(values: Vec<String>, name: &str) -> Result<(), ManifestError> {
    let mut seen = Vec::new();
    for value in values {
        if seen.contains(&value) {
            return Err(ManifestError::new(format!("{name} 重复包含 {value}")));
        }
        seen.push(value);
    }
    Ok(())
}
