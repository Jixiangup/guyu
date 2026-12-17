//! 控制台界面状态：路由、登录流程、选集、追更与运行。
//!
//! 所有可变状态集中在这里，渲染函数只读；动作由方法驱动并通过 `cx.notify()`
//! 触发重绘。这样页面代码保持无状态，便于用单元测试覆盖选择与提交逻辑。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Window, base::input::InputState,
};
use guyu_ui::GuyuTheme;

use super::{
    fixtures,
    model::{EpisodeState, LibraryFilter, Media, Run, RunEventEntry, RunStatus},
};

/// 搜索台快捷键：macOS 用 Command，其余平台用 Control。
#[cfg(target_os = "macos")]
pub const SEARCH_SHORTCUT: &str = "cmd-k";
/// 搜索台快捷键：macOS 用 Command，其余平台用 Control。
#[cfg(not(target_os = "macos"))]
pub const SEARCH_SHORTCUT: &str = "ctrl-k";

/// 集网格全选快捷键，与平台约定一致。
#[cfg(target_os = "macos")]
pub const SELECT_ALL_SHORTCUT: &str = "cmd-a";
/// 集网格全选快捷键，与平台约定一致。
#[cfg(not(target_os = "macos"))]
pub const SELECT_ALL_SHORTCUT: &str = "ctrl-a";

gpui_kit::actions!([
    /// 打开或关闭搜索台。
    StudioSearch,
    /// 关闭最上层浮层。
    StudioDismiss,
    /// 搜索台选中下一项。
    StudioNext,
    /// 搜索台选中上一项。
    StudioPrev,
    /// 打开搜索台当前选中项。
    StudioActivate,
    /// 剧场主视觉上一部。
    StudioHeroPrev,
    /// 剧场主视觉下一部。
    StudioHeroNext,
    /// 在集网格里全选已播。
    StudioSelectAll,
    /// 在集网格里清空选择。
    StudioClearSelection,
]);

/// 一次点播单次提交给宿主的集号上限。
pub const DEMAND_BATCH: usize = 100;

/// 集网格每页展示的集数。
pub const EPISODE_PAGE_SIZE: usize = 100;

/// `http.fetch` 的能力 ID：批准的域名范围决定它能访问哪些主机。
const CAP_HTTP_FETCH: &str = "http.fetch";

/// 当前页面。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// 剧场首页。
    Theater,
    /// 搜索页：数据源命中的完整结果，按结构类型分组。
    Search,
    /// 片库。
    Library,
    /// 媒体详情，带当前季。
    Detail {
        /// 媒体 ID。
        media_id: String,
        /// 季号。
        season: u32,
    },
    /// 运行页。
    Runs,
    /// 方案编排：宿主当前只支持单个默认方案。
    Profiles,
    /// 扩展：已安装列表、官方目录与离线安装。
    Extensions,
    /// 设置：宿主配置、外观与关于。
    Settings,
}

/// 一条任务事件是否值得记进「事件」流。
///
/// 下载/上传时宿主每秒推好几条带字节与速率的事件，那是进度而不是「发生过的事」；
/// 只有状态、步骤、分集结果或错误变化才算里程碑。进度本身由运行上的进度条表达。
pub fn is_milestone(previous: Option<&Run>, event: &guyu_api::TaskEvent) -> bool {
    let Some(run) = previous else {
        return true;
    };
    // 带传输进度的文案每帧都在变（字节数、速率），不能当里程碑。
    let progress_only = event.transfer.is_some();
    run.status != super::adapter::map_status(event.status)
        || event
            .step_label
            .as_ref()
            .is_some_and(|label| label != &run.step_label)
        || (!progress_only
            && event
                .message
                .as_ref()
                .is_some_and(|message| message != &run.message))
        || items_changed(run, &event.items)
        || event.error.is_some()
}

/// 分集结果是否真的变了。
///
/// 宿主每条事件都带整份分集列表，只要列表非空就记一条，下载进度每推一次都会
/// 被当成新事件；只有集号、状态或失败原因变化才算里程碑。
fn items_changed(run: &Run, items: &[guyu_api::EpisodeItem]) -> bool {
    // 事件没带分集列表时沿用旧结果（与 apply_event_to_runs 一致），不算变化。
    !items.is_empty()
        && (run.items.len() != items.len()
            || run.items.iter().zip(items).any(|(item, event_item)| {
                item.episode != event_item.episode
                    || item.state != super::adapter::map_item_status(event_item.status)
                    || item.error != event_item.error
            }))
}

/// 输入框事件是不是「内容真的变了」。
///
/// `InputEvent` 还包含 Focus、Blur 与 PressEnter；窗口失去再获得焦点时输入框会
/// 重新聚焦并发一次 Focus，若把它当成输入变化，就会在用户什么都没做时重查数据源。
pub fn is_input_change(event: &gpui_kit::base::input::InputEvent) -> bool {
    matches!(event, gpui_kit::base::input::InputEvent::Change)
}

/// 当前浮层。同一时间最多一个。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Overlay {
    /// 没有浮层。
    None,
    /// 搜索台。
    Search,
    /// 运行抽屉。
    RunDrawer(String),
    /// 演职员弹层。
    Cast(String),
    /// 简介弹层。
    Overview(String),
    /// 追更设置弹层。
    Follow(String),
    /// 扩展配置弹层，参数是扩展名。
    ExtensionConfig(String),
    /// 扩展能力授权弹层，参数是扩展名。
    ExtensionGrants(String),
}

/// 登录表单状态。
pub struct ConnectForm {
    /// 服务器地址。
    pub server: Entity<InputState>,
    /// API Key。
    pub key: Entity<InputState>,
    /// 连接名称。
    pub name: Entity<InputState>,
    /// 是否记住连接。
    pub remember: bool,
    /// 是否明文显示 Key。
    pub show_key: bool,
    /// 当前进行中的动作。测试与连接互斥，避免并发请求。
    pub busy: ConnectBusy,
    /// 校验或连接结果。
    pub status: Option<ConnectStatus>,
}

/// 连接表单正在进行的动作。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConnectBusy {
    /// 空闲。
    #[default]
    Idle,
    /// 正在测试连接。
    Testing,
    /// 正在连接。
    Connecting,
}

impl ConnectBusy {
    /// 是否有请求在跑。
    pub fn is_busy(self) -> bool {
        !matches!(self, Self::Idle)
    }

    /// 是否正在测试连接。
    pub fn is_testing(self) -> bool {
        matches!(self, Self::Testing)
    }

    /// 是否正在连接。
    pub fn is_connecting(self) -> bool {
        matches!(self, Self::Connecting)
    }
}

/// 连接结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectStatus {
    /// 是否成功。
    pub ok: bool,
    /// 说明文字。
    pub message: String,
}

/// 追更排期。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FollowSchedule {
    /// 每周几：`一`…`日`，空表示不指定。
    pub weekday: Option<String>,
    /// 播出时刻，形如 `10:00`。
    pub time: Option<String>,
}

/// 控制台界面状态。
pub struct StudioApp {
    /// 当前主题。
    pub theme: GuyuTheme,
    /// 是否已连接宿主。
    pub connected: bool,
    /// 是否还没有任何数据：真实宿主为空时界面显示空状态，而不是演示数据。
    pub bootstrap_data: bool,
    /// 点播提交中的提示；为空表示空闲。
    pub demanding: Option<String>,
    /// 等待切到主窗口的会话；由渲染阶段消费。
    pub pending_session: Option<SessionPayload>,
    /// 扩展页数据：已安装扩展与官方目录。
    pub extensions: ExtensionsView,
    /// 宿主当前的默认方案；`None` 表示还没读到或读取失败。
    pub profile: Option<guyu_api::Profile>,
    /// 默认方案是否正在保存。
    pub profile_saving: bool,
    /// 默认方案读取/保存失败的原因。
    pub profile_error: Option<String>,
    /// 当前方案拖拽的落点行下标。
    pub profile_drop_target: Option<usize>,
    /// 正在编辑的扩展配置；`None` 表示没有打开配置弹层。
    pub extension_config: Option<ExtensionConfigEditor>,
    /// 正在编辑的扩展能力授权；`None` 表示没有打开授权弹层。
    pub grant_editor: Option<GrantEditor>,
    /// 等用户授权后要继续的操作。
    pub pending_action: Option<PendingAction>,
    /// 从授权弹层跳去配置扩展：保存配置后重新读声明，再回到授权。
    pub resume_after_reload: bool,
    /// 设置页数据：宿主配置与环境信息。
    pub settings: SettingsView,
    /// 搜索台的数据源搜索结果。
    pub search: SearchState,
    /// 搜索批次号：输入变化后旧结果直接丢弃。
    pub search_generation: u64,
    /// 剧场主视觉当前展示第几部作品。
    pub hero_index: usize,
    /// 上一部作品的背景图：轮播时垫在新图下面，做交叉淡入。
    pub hero_previous_backdrop: Option<String>,
    /// 鼠标是否停在主视觉上；悬停时暂停自动轮播。
    pub hero_hovered: bool,
    /// 是否允许自动轮播。只在真正连接宿主后开启，测试里构造的应用不会启动计时器。
    pub auto_rotate: bool,
    /// 上一次切换主视觉的时刻；手动切换会把下一次自动切换往后推。
    pub hero_switched_at: std::time::Instant,
    /// 返回栈：记录访问过的页面，供标题栏的前进 / 后退使用。
    pub history: Vec<Route>,
    /// 前进栈：后退之后再导航会清空它，和常见导航一致。
    pub future: Vec<Route>,
    /// 正在加入媒体库的作品标题；`None` 表示没有在提交。
    pub search_saving: Option<String>,
    /// 等授权后要加入媒体库的作品。
    pub pending_add: Option<guyu_api::MediaFound>,
    /// 最近一次从宿主读到的任务。
    pub host_tasks: Vec<guyu_api::TaskRow>,
    /// 最近一次从宿主读到的媒体；媒体由宿主持有，这里只是显示用的快照。
    pub host_media: Vec<guyu_api::MediaRecord>,
    /// 事件流是否在线。
    pub events_live: bool,
    /// 窗口当前是否在前台；后台事件据此决定要不要发系统通知。
    pub window_active: bool,
    /// 事件流派次：换连接后旧流派的事件会被丢弃。
    pub event_generation: u64,
    /// 当前会话的客户端；连接成功后才有。
    pub client: Option<guyu_client::Client>,
    /// 当前连接的展示名与地址，用于顶栏与状态提示。
    pub connection: Option<(String, String)>,
    /// 登录表单。
    pub connect: ConnectForm,
    /// 全部媒体。
    pub media: Vec<Media>,
    /// 全部运行。
    pub runs: Vec<Run>,
    /// 最近收到的运行事件，按时间倒序；最多保留 30 条。
    pub run_events: Vec<RunEventEntry>,
    /// 追更中的媒体 ID。
    pub following: HashSet<String>,
    /// 追更排期覆盖。
    pub schedules: HashMap<String, FollowSchedule>,
    /// 追更设置弹层里的草稿排期，保存时才写回。
    pub follow_draft: FollowSchedule,
    /// 追更时刻输入框，形如 `10:00`。
    pub follow_time_input: Entity<InputState>,
    /// 方案名输入框。
    pub profile_name_input: Entity<InputState>,
    /// 主内容滚动区，用于拖拽到边缘时自动滚动。
    pub studio_scroll: gpui_kit::ScrollHandle,
    /// 当前页面。
    pub route: Route,
    /// 当前浮层。
    pub overlay: Overlay,
    /// 正在退场的浮层；`overlay` 已经是 `None` 时仍会保留 160ms 播退场动画。
    pub closing_overlay: Option<Overlay>,
    /// 当前选中的集号。
    pub selection: BTreeSet<u32>,
    /// 上次点击的集号，用于 Shift 区间选择。
    pub last_episode: Option<u32>,
    /// 集网格当前页。
    pub episode_page: usize,
    /// 片库类型过滤。
    pub library_filter: LibraryFilter,
    /// 搜索页的类型过滤。与片库各存一份：两个页面的筛选互不干扰。
    pub search_filter: LibraryFilter,
    /// 当前指针悬停的媒体；海报卡的抬升动画据此决定目标值。
    pub hovered_media: Option<String>,
    /// 当前指针悬停的集格子；`(季号, 集号)`，用于选集格子的悬停过渡。
    pub hovered_episode: Option<(u32, u32)>,
    /// 搜索台输入状态。
    pub search_input: Entity<InputState>,
    /// 搜索台结果下标。
    pub search_index: usize,
    /// 搜索关键字。
    pub query: String,
    /// 最近一条提示文案。
    pub notice: Option<String>,
    /// 正在退场的提示文案；`notice` 已空时仍保留 120ms。
    pub closing_notice: Option<String>,
    /// 集号区间输入状态。
    pub range_input: Entity<InputState>,
    /// 集号区间的解析错误。
    pub selection_error: Option<String>,
    /// 根视图焦点，键盘命令的派发起点。
    pub focus_handle: FocusHandle,
    /// 是否已经完成首次聚焦。键盘命令依赖焦点，首帧渲染后再聚焦才有效。
    pub focus_ready: bool,
}

impl StudioApp {
    /// 创建控制台状态。输入状态需要窗口，因此只能在窗口创建回调里构造。
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // 登录窗口：`GUYU_STUDIO_AUTOCONNECT` 只在这一次生效。
        Self::build(window, cx, true)
    }

    /// 构造实例。`allow_autoconnect` 为假时跳过联调自动连接。
    ///
    /// 主界面窗口是连接成功后才新开的，如果它也执行自动连接，就会无限开新窗口。
    fn build(window: &mut Window, cx: &mut Context<Self>, allow_autoconnect: bool) -> Self {
        let server = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("http://127.0.0.1:5266");
            state.set_value("http://127.0.0.1:5266", window, cx);
            state
        });
        // 默认留空：演示用的 Key 不能预填，否则用户会以为连的是真实宿主。
        let key = cx.new(|cx| InputState::new(window, cx).placeholder("GUYU_API_KEY"));
        let name = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("例如 客厅 NAS");
            state.set_value("本机", window, cx);
            state
        });

        // 上次连接过的宿主：地址、名称、Key 都回填，用户不用每次重填。
        let saved = super::preferences::Preferences::load().connection;
        let remember = true;
        if let Some(saved) = saved
            .as_ref()
            .filter(|saved| saved.is_usable() && !saved.name.is_empty())
        {
            name.update(cx, |state, cx| {
                state.set_value(saved.name.clone(), window, cx);
            });
        }
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("输入剧名或片名…"));
        let range_input = cx.new(|cx| InputState::new(window, cx).placeholder("如 1-5,9"));
        let follow_time_input = cx.new(|cx| InputState::new(window, cx).placeholder("如 10:00"));
        let profile_name_input = cx.new(|cx| InputState::new(window, cx).placeholder("方案名"));

        let demo = std::env::var_os("GUYU_STUDIO_DEMO").is_some();
        let (_media, _runs, following, schedules) = if demo {
            let mut following = HashSet::new();
            following.insert("m6".to_owned());
            following.insert("m1".to_owned());
            let mut schedules = HashMap::new();
            schedules.insert(
                "m1".to_owned(),
                FollowSchedule {
                    weekday: Some("三".to_owned()),
                    time: Some("18:00".to_owned()),
                },
            );
            (fixtures::media(), fixtures::runs(), following, schedules)
        } else {
            (Vec::new(), Vec::new(), HashSet::new(), HashMap::new())
        };

        let focus_handle = cx.focus_handle();

        // 开发辅助：预填登录信息，便于本机联调与截图，不改变正常启动路径。
        // 浏览器端只能从页面所在源请求宿主：地址固定为当前页面来源，不给用户改。
        if let Some(origin) = super::platform::page_origin() {
            server.update(cx, |state, cx| state.set_value(origin, window, cx));
        }
        if let Ok(text) = std::env::var("GUYU_STUDIO_SERVER") {
            server.update(cx, |state, cx| state.set_value(text.clone(), window, cx));
        }
        if let Some(saved) = saved.as_ref().filter(|saved| saved.is_usable()) {
            server.update(cx, |state, cx| {
                state.set_value(saved.server.clone(), window, cx);
            });
            key.update(cx, |state, cx| {
                state.set_value(saved.api_key.clone(), window, cx);
            });
        }
        if let Ok(text) = std::env::var("GUYU_STUDIO_KEY") {
            key.update(cx, |state, cx| state.set_value(text.clone(), window, cx));
        }

        let mut app = Self {
            theme: match super::preferences::Preferences::load().appearance {
                guyu_ui::Appearance::Dark => GuyuTheme::dark(),
                guyu_ui::Appearance::Paper => GuyuTheme::paper(),
            },
            connected: false,
            bootstrap_data: false,
            demanding: None,
            pending_session: None,
            extensions: ExtensionsView::default(),
            profile: None,
            profile_saving: false,
            profile_error: None,
            profile_drop_target: None,
            extension_config: None,
            grant_editor: None,
            pending_action: None,
            resume_after_reload: false,
            settings: SettingsView::default(),
            hero_index: 0,
            hero_previous_backdrop: None,
            hero_hovered: false,
            auto_rotate: false,
            hero_switched_at: std::time::Instant::now(),
            history: Vec::new(),
            future: Vec::new(),
            search: SearchState::Idle,
            search_generation: 0,
            search_saving: None,
            pending_add: None,
            host_tasks: Vec::new(),
            host_media: Vec::new(),
            events_live: false,
            window_active: true,
            event_generation: 0,
            client: None,
            connection: None,
            connect: ConnectForm {
                server,
                key,
                name,
                remember,
                show_key: false,
                busy: ConnectBusy::Idle,
                status: None,
            },
            // 默认从空开始，连上宿主后只显示宿主的真实数据。演示数据只在显式
            // 打开 `GUYU_STUDIO_DEMO` 时载入，避免把它当成真实数据看。
            media: Vec::new(),
            runs: Vec::new(),
            run_events: Vec::new(),
            following,
            schedules,
            follow_draft: FollowSchedule::default(),
            follow_time_input,
            profile_name_input,
            studio_scroll: gpui_kit::ScrollHandle::new(),
            route: Route::Theater,
            overlay: Overlay::None,
            closing_overlay: None,
            selection: BTreeSet::new(),
            last_episode: None,
            episode_page: 0,
            library_filter: LibraryFilter::All,
            search_filter: LibraryFilter::All,
            hovered_media: None,
            hovered_episode: None,
            search_input,
            search_index: 0,
            query: String::new(),
            notice: None,
            closing_notice: None,
            range_input,
            selection_error: None,
            focus_handle,
            focus_ready: false,
        };

        // 开发辅助：只用于截图与本地核对，不改变正常启动路径。
        // 预置搜索台内容：打开搜索型浮层并填好输入框。
        if let Ok(query) = std::env::var("GUYU_STUDIO_QUERY") {
            app.query = query.clone();
            app.overlay = Overlay::Search;
            app.search_input.update(cx, |state, cx| {
                state.set_value(query, window, cx);
            });
        }
        if std::env::var("GUYU_STUDIO_THEME").as_deref() == Ok("paper") {
            app.theme = GuyuTheme::paper();
        }
        if let Ok(route) = std::env::var("GUYU_STUDIO_ROUTE") {
            // 截图与联调入口：没有演示数据时这些页面没有内容，因此一并载入。
            if !demo {
                app.load_demo_data();
            }
            app.connected = true;
            app.route = match route.as_str() {
                "search" => Route::Search,
                "library" => Route::Library,
                "runs" => Route::Runs,
                "profiles" => Route::Profiles,
                "extensions" => Route::Extensions,
                "settings" => Route::Settings,
                other if other.starts_with("detail:") => Route::Detail {
                    media_id: other.trim_start_matches("detail:").to_owned(),
                    season: 1,
                },
                _ => Route::Theater,
            };
            match app.route {
                Route::Extensions => app.reload_extensions(cx),
                Route::Settings => app.reload_settings(cx),
                _ => {}
            }
            if let Route::Detail { media_id, season } = app.route.clone() {
                app.episode_page = 0;
                app.reset_selection_for(&media_id, season);
                app.sync_range_input(window, cx);
            }
            match std::env::var("GUYU_STUDIO_OVERLAY").as_deref() {
                Ok("search") => app.overlay = Overlay::Search,
                Ok("drawer") => app.overlay = Overlay::RunDrawer("r2".to_owned()),
                Ok("cast") => app.overlay = Overlay::Cast("m1".to_owned()),
                Ok("overview") => app.overlay = Overlay::Overview("m1".to_owned()),
                Ok("follow") => app.overlay = Overlay::Follow("m1".to_owned()),
                _ => {}
            }
        }

        cx.subscribe(
            &app.range_input,
            |app, _, event: &gpui_kit::base::input::InputEvent, cx| {
                if !is_input_change(event) {
                    return;
                }
                let text = app.range_input.read(cx).value().to_string();
                match app.set_selection_from_text(&text) {
                    Ok(()) => app.selection_error = None,
                    Err(error) => app.selection_error = Some(error),
                }
                cx.notify();
            },
        )
        .detach();

        cx.subscribe(
            &app.search_input,
            |app, _, event: &gpui_kit::base::input::InputEvent, cx| {
                // 输入框的 Focus/Blur 也走这个订阅：切回窗口时重新聚焦会触发一次，
                // 不加判断就会在没改内容时再发一次数据源请求。
                if !is_input_change(event) {
                    return;
                }
                app.query = app.search_input.read(cx).value().to_string();
                app.search_index = 0;
                // 输入停下后自动查一次数据源，让用户先看到匹配结果再决定点播。
                app.schedule_search(cx);
                cx.notify();
            },
        )
        .detach();

        cx.subscribe(
            &app.profile_name_input,
            |app, _, _: &gpui_kit::base::input::InputEvent, cx| {
                let name = app.profile_name_input.read(cx).value().to_string();
                if let Some(profile) = app.profile.as_mut() {
                    profile.name = name;
                    app.profile_error = None;
                    cx.notify();
                }
            },
        )
        .detach();

        for state in [
            app.connect.server.clone(),
            app.connect.key.clone(),
            app.connect.name.clone(),
        ] {
            cx.subscribe(
                &state,
                |app, _, _: &gpui_kit::base::input::InputEvent, cx| {
                    app.connect.status = None;
                    cx.notify();
                },
            )
            .detach();
        }

        // 浏览器联调：带 `#studio-demo/...` 前缀时直接进入主界面，便于核对渲染。
        if let Some(hash) = super::platform::demo_hash() {
            app.connected = true;
            app.route = if hash.contains("library") {
                Route::Library
            } else if hash.contains("runs") {
                Route::Runs
            } else if let Some(media_id) = hash.split("detail/").nth(1) {
                app.reset_selection_for(media_id, 1);
                app.sync_range_input(window, cx);
                Route::Detail {
                    media_id: media_id.to_owned(),
                    season: 1,
                }
            } else {
                Route::Theater
            };
        }

        // 开发辅助：带地址与 Key 启动时自动发起一次连接，用于本机联调。
        if allow_autoconnect && std::env::var_os("GUYU_STUDIO_AUTOCONNECT").is_some() {
            app.connect(window, cx);
        }

        app
    }

    /// 用已完成的连接创建主界面实例。
    ///
    /// 与 [`StudioApp::new`] 的区别只在于一上来就是已连接状态：登录窗口关掉后，
    /// 主窗口直接从宿主数据开始渲染，不再经历一次登录界面。
    pub fn new_connected(
        window: &mut Window,
        cx: &mut Context<Self>,
        session: SessionPayload,
    ) -> Self {
        let mut app = Self::build(window, cx, false);
        app.connected = true;
        app.route = Route::Theater;
        // 截图与联调入口：让新窗口直接落在指定页面。
        if let Ok(route) = std::env::var("GUYU_STUDIO_ROUTE") {
            app.route = match route.as_str() {
                "search" => Route::Search,
                "library" => Route::Library,
                "runs" => Route::Runs,
                "profiles" => Route::Profiles,
                "extensions" => Route::Extensions,
                "settings" => Route::Settings,
                other if other.starts_with("detail:") => Route::Detail {
                    media_id: other.trim_start_matches("detail:").to_owned(),
                    season: 1,
                },
                _ => Route::Theater,
            };
        }
        app.client = Some(session.client);
        app.connection = Some(session.connection);
        app.apply_snapshot(session.tasks, session.media);
        app.save_preferences(cx);
        // 后台订阅与扩展列表属于「窗口开好之后」的事：窗口切换本身不依赖它们，
        // 而它们会立刻发起网络请求。测试要验证的是窗口顺序，不该被网络线程干扰。
        if session.bootstrap {
            // 自动轮播同样只在真正连上宿主后启动：测试构造的应用没有计时器。
            app.start_hero_rotation(cx);
            app.start_event_stream(cx);
            // 开发辅助：搜索词已在登录窗口预填，连上宿主后再搜一次（这时才有客户端）。
            if std::env::var_os("GUYU_STUDIO_QUERY").is_some() {
                app.schedule_search(cx);
            }
            // 扩展列表与能力批准要提前拿到：调用扩展前的授权预检依赖它，
            // 否则「还没读过」会被当成「未授权」，每次操作都白弹一次授权层。
            app.reload_extensions(cx);
            if matches!(app.route, Route::Settings) {
                app.reload_settings(cx);
            }
        }
        app
    }

    /// 把当前设置写回 `~/.guyu/console.json`。
    ///
    /// 设置只包含外观与上次连接；媒体等业务数据留在宿主。
    pub fn save_preferences(&self, cx: &App) {
        let connection = self
            .connect
            .remember
            .then(|| super::preferences::SavedConnection {
                server: self.connect.server.read(cx).value().trim().to_owned(),
                name: self.connect.name.read(cx).value().trim().to_owned(),
                api_key: self.connect.key.read(cx).value().trim().to_owned(),
            });

        super::preferences::Preferences {
            appearance: self.theme.appearance,
            connection: connection.filter(|saved| !saved.server.is_empty()),
        }
        .save();
    }

    /// 切换深浅主题，并把选择记进本机偏好。
    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.theme = match self.theme.appearance {
            guyu_ui::Appearance::Dark => GuyuTheme::paper(),
            guyu_ui::Appearance::Paper => GuyuTheme::dark(),
        };
        self.theme.clone().install(cx);
        self.save_preferences(cx);
        cx.notify();
    }

    /// 按 ID 取媒体。
    pub fn media(&self, id: &str) -> Option<&Media> {
        self.media.iter().find(|media| media.id == id)
    }

    /// 按 ID 取运行。
    pub fn run(&self, id: &str) -> Option<&Run> {
        self.runs.iter().find(|run| run.id == id)
    }

    /// 当前详情页的媒体。
    pub fn current_media(&self) -> Option<&Media> {
        match &self.route {
            Route::Detail { media_id, .. } => self.media(media_id),
            _ => None,
        }
    }

    /// 当前详情页的季号。
    pub fn current_season(&self) -> u32 {
        match &self.route {
            Route::Detail { season, .. } => *season,
            _ => 1,
        }
    }

    /// 某部媒体的运行，按更新时间倒序。
    pub fn runs_of(&self, media_id: &str) -> Vec<&Run> {
        self.runs
            .iter()
            .filter(|run| run.media_id == media_id)
            .collect()
    }

    /// 电影的「正片」状态：从挂在这部电影上的运行记录汇总。
    ///
    /// 电影没有季与集，不能让界面用集状态推断；优先级与剧集一致：
    /// 已入库 → 点播中 → 待选源 → 失败 → 未点播。
    pub fn movie_state(&self, media_id: &str) -> EpisodeState {
        let runs: Vec<&Run> = self
            .runs
            .iter()
            .filter(|run| run.media_id == media_id)
            .collect();

        if runs.iter().any(|run| run.status == RunStatus::Done) {
            EpisodeState::InLibrary
        } else if runs
            .iter()
            .any(|run| matches!(run.status, RunStatus::Running | RunStatus::Queued))
        {
            EpisodeState::Running
        } else if runs.iter().any(|run| run.status == RunStatus::Parked) {
            EpisodeState::Parked
        } else if runs
            .iter()
            .any(|run| matches!(run.status, RunStatus::Partial | RunStatus::Failed))
        {
            EpisodeState::Failed
        } else {
            EpisodeState::Requested
        }
    }

    /// 需要处理的运行：待选源与失败。
    pub fn attention_runs(&self) -> Vec<&Run> {
        self.runs
            .iter()
            .filter(|run| matches!(run.status, RunStatus::Parked | RunStatus::Failed))
            .collect()
    }

    /// 活动运行。
    pub fn active_runs(&self) -> Vec<&Run> {
        self.runs
            .iter()
            .filter(|run| run.status.is_active())
            .collect()
    }

    /// 是否追更某部媒体。
    pub fn is_following(&self, media_id: &str) -> bool {
        self.following.contains(media_id)
    }

    /// 剧场主视觉的候选作品：与「全部影片」同一顺序，切换结果可预期。
    pub fn hero_candidates(&self) -> &[Media] {
        &self.media
    }

    /// 主视觉当前展示的作品；片库为空时返回 `None`。
    pub fn hero_media(&self) -> Option<&Media> {
        let candidates = self.hero_candidates();
        if candidates.is_empty() {
            return None;
        }
        candidates.get(self.hero_index.min(candidates.len() - 1))
    }

    /// 主视觉自动轮播的间隔。
    pub const HERO_ROTATE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(8);

    /// 现在该不该自动翻到下一部。
    ///
    /// 只在剧场首页、没有浮层、窗口在前台、鼠标不在主视觉上时翻页；任何一条不满足
    /// 就只是「暂停」，计时器继续走，条件恢复后自动接着轮播。
    pub fn should_auto_rotate(&self) -> bool {
        self.auto_rotate
            && matches!(self.route, Route::Theater)
            && matches!(self.overlay, Overlay::None)
            && self.window_active
            && !self.hero_hovered
            && self.hero_candidates().len() > 1
    }

    /// 启动主视觉自动轮播。
    ///
    /// 只有真正连上宿主后才调用：演示与测试构造的应用不启动计时器，
    /// 否则无头测试里的 `run_until_parked` 会一直推进这个循环。
    ///
    /// 这里用小步轮询而不是「睡 8 秒」：手动切换会把 `hero_switched_at` 推后，
    /// 轮询才能在用户刚点过圆点后又等满一整个间隔，而不是提前跳走。
    pub fn start_hero_rotation(&mut self, cx: &mut Context<Self>) {
        self.auto_rotate = true;
        self.hero_switched_at = std::time::Instant::now();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(250))
                    .await;
                let keep_running = this
                    .update(cx, |app, cx| {
                        if app.should_auto_rotate()
                            && app.hero_switched_at.elapsed() >= Self::HERO_ROTATE_INTERVAL
                        {
                            app.cycle_hero(1, cx);
                        }
                        app.auto_rotate
                    })
                    .unwrap_or(false);
                if !keep_running {
                    break;
                }
            }
        })
        .detach();
    }

    /// 在主视觉里前后切换作品，循环。
    pub fn cycle_hero(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.hero_candidates().len();
        if count == 0 {
            return;
        }
        let next = self.hero_index as isize + delta;
        self.show_hero(next.rem_euclid(count as isize) as usize, cx);
    }

    /// 跳到指定的主视觉作品。
    pub fn select_hero(&mut self, index: usize, cx: &mut Context<Self>) {
        let count = self.hero_candidates().len();
        if index >= count || index == self.hero_index {
            return;
        }
        self.show_hero(index, cx);
    }

    /// 切换主视觉并记住上一张背景图。
    ///
    /// 只换下标会让背景图像「啪」地跳过去；把上一张留在下面，新图淡入即可，
    /// 中间不会露出底色。
    fn show_hero(&mut self, index: usize, cx: &mut Context<Self>) {
        if index == self.hero_index {
            return;
        }
        self.hero_previous_backdrop = self
            .hero_media()
            .and_then(|media| media.backdrop_url.clone());
        self.hero_index = index;
        // 手动切换也算一次切换：下一次自动轮播从这一刻重新计时。
        self.hero_switched_at = std::time::Instant::now();
        cx.notify();
    }

    /// 导航到另一个页面，并记入返回栈。
    ///
    /// 标题栏的「后退 / 前进」围绕这两个栈工作；后退后再导航会丢弃前进栈，
    /// 与浏览器和大多数桌面应用一致。
    pub fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        if self.route == route {
            return;
        }
        self.history.push(self.route.clone());
        self.future.clear();
        self.route = route;
        cx.notify();
    }

    /// 是否有可后退的页面。
    pub fn can_go_back(&self) -> bool {
        !self.history.is_empty()
    }

    /// 是否有可前进的页面。
    pub fn can_go_forward(&self) -> bool {
        !self.future.is_empty()
    }

    /// 后退：把当前页面压进前进栈。
    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        let Some(previous) = self.history.pop() else {
            return;
        };
        self.future.push(self.route.clone());
        self.route = previous;
        cx.notify();
    }

    /// 前进：把当前页面压回返回栈。
    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        let Some(next) = self.future.pop() else {
            return;
        };
        self.history.push(self.route.clone());
        self.route = next;
        cx.notify();
    }

    /// 重新读一次任务列表，并用它替换本地运行快照。
    pub fn refresh_tasks(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let Ok(tasks) = client.list_tasks().await else {
                return;
            };
            this.update(cx, |app, cx| {
                app.refresh_from_rows(&tasks, cx);
                app.host_tasks = tasks;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 刷新当前页面依赖的数据。
    ///
    /// 每个页面读的东西不同：剧场/片库/详情读媒体，运行读任务，搜索重查数据源，
    /// 扩展与设置各自重读自己的接口。
    pub fn refresh_current(&mut self, cx: &mut Context<Self>) {
        match &self.route {
            Route::Theater | Route::Library | Route::Detail { .. } => self.refresh_media(cx),
            Route::Runs => self.refresh_tasks(cx),
            Route::Search => self.schedule_search(cx),
            Route::Extensions => self.reload_extensions(cx),
            Route::Settings => self.reload_settings(cx),
            // 方案页与扩展列表读同一份宿主声明，重读它就够。
            Route::Profiles => self.reload_extensions(cx),
        }
    }

    /// 打开媒体详情，并重置选集与分页。
    pub fn open_media(&mut self, media_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_media_id(media_id, cx);
        self.sync_range_input(window, cx);
    }

    /// 打开媒体详情但不碰输入框。
    ///
    /// 授权弹层里恢复的操作没有窗口，只能先切页面；集号输入框会在下一次同步时更新。
    pub fn open_media_id(&mut self, media_id: &str, cx: &mut Context<Self>) {
        let season = self
            .media(media_id)
            // 打开详情时默认落在最新一季：多季剧进来就能看到当前集。
            .and_then(|media| media.seasons.last().map(|season| season.number))
            .unwrap_or(1);
        self.navigate(
            Route::Detail {
                media_id: media_id.to_owned(),
                season,
            },
            cx,
        );
        self.close_overlay(cx);
        self.episode_page = 0;
        self.last_episode = None;
        self.reset_selection();
        cx.notify();
    }

    /// 把当前选择写回集号输入框，避免两个入口显示不一致。
    pub fn sync_range_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text =
            super::model::format_episodes(&self.selection.iter().copied().collect::<Vec<_>>())
                .replace('–', "-")
                .replace('、', ",");
        self.range_input
            .update(cx, |state, cx| state.set_value(text, window, cx));
    }

    /// 切换详情页的季。
    pub fn select_season(&mut self, season: u32, window: &mut Window, cx: &mut Context<Self>) {
        if let Route::Detail {
            media_id,
            season: current,
        } = &mut self.route
        {
            *current = season;
            let media_id = media_id.clone();
            self.episode_page = 0;
            self.last_episode = None;
            self.reset_selection_for(&media_id, season);
        }
        self.sync_range_input(window, cx);
        cx.notify();
    }

    /// 按当前路由重置默认选中：已播未入库的集；超过单次上限时留空。
    fn reset_selection(&mut self) {
        let (media_id, season) = match &self.route {
            Route::Detail { media_id, season } => (media_id.clone(), *season),
            _ => return,
        };
        self.reset_selection_for(&media_id, season);
    }

    fn reset_selection_for(&mut self, media_id: &str, season_number: u32) {
        self.selection.clear();
        let Some(media) = self.media(media_id) else {
            return;
        };
        let Some(season) = media.season(season_number) else {
            return;
        };
        let missing = season.missing();
        if missing.len() <= DEMAND_BATCH {
            self.selection.extend(missing);
        }
    }

    /// 切换某一集。`extend` 为真时按上次点击位置做区间选择。
    pub fn toggle_episode(&mut self, episode: u32, extend: bool, cx: &mut Context<Self>) {
        let Some(media) = self.current_media() else {
            return;
        };
        let season_number = self.current_season();
        let Some(season) = media.season(season_number) else {
            return;
        };
        let aired = season.aired.clone();
        if !aired.contains(&episode) {
            return;
        }

        if extend {
            if let Some(anchor) = self.last_episode {
                let (from, to) = if anchor <= episode {
                    (anchor, episode)
                } else {
                    (episode, anchor)
                };
                let select = !self.selection.contains(&episode);
                for candidate in from..=to {
                    if !aired.contains(&candidate) {
                        continue;
                    }
                    if select {
                        self.selection.insert(candidate);
                    } else {
                        self.selection.remove(&candidate);
                    }
                }
            } else {
                self.selection.insert(episode);
            }
        } else if !self.selection.remove(&episode) {
            self.selection.insert(episode);
        }

        self.last_episode = Some(episode);
        cx.notify();
    }

    /// 快捷选择：未入库 / 全部已播 / 最近 20 集 / 清空。
    pub fn apply_preset(&mut self, preset: Preset, window: &mut Window, cx: &mut Context<Self>) {
        let Some(media) = self.current_media() else {
            return;
        };
        let season_number = self.current_season();
        let Some(season) = media.season(season_number) else {
            return;
        };
        let aired = season.aired.clone();

        self.selection = match preset {
            Preset::Missing => season.missing().into_iter().collect(),
            Preset::All => aired.iter().copied().collect(),
            Preset::Recent => aired.iter().rev().take(20).copied().collect(),
            Preset::Clear => BTreeSet::new(),
        };
        self.last_episode = None;
        self.selection_error = None;

        let text =
            super::model::format_episodes(&self.selection.iter().copied().collect::<Vec<_>>())
                .replace('–', "-")
                .replace('、', ",");
        self.range_input
            .update(cx, |state, cx| state.set_value(text, window, cx));
        cx.notify();
    }

    /// 用集号区间文本替换当前选择。
    ///
    /// # Errors
    ///
    /// 语法错误、越界或区间反序时返回中文错误文案，界面就地展示。
    pub fn set_selection_from_text(&mut self, text: &str) -> Result<(), String> {
        let Some(media) = self.current_media() else {
            return Err("当前页面没有媒体".to_owned());
        };
        let season_number = self.current_season();
        let Some(season) = media.season(season_number) else {
            return Err("当前媒体没有这一季".to_owned());
        };
        let episodes = parse_episode_range(text, season.count)?;
        self.selection = episodes.into_iter().collect();
        Ok(())
    }

    /// 开始点播。
    ///
    /// 没选具体集时等价于「全部已播」。超过单次上限时按 [`DEMAND_BATCH`] 拆成
    /// 多个运行，每个运行独立推进、独立重试。
    pub fn demand(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ensure_authorized(PendingAction::Demand, cx) {
            return;
        }
        self.demand_now(window, cx);
    }

    /// 授权完成后提交点播。没有窗口，输入框靠下一次同步清空。
    fn demand_after_grants(&mut self, cx: &mut Context<Self>) {
        self.submit_demand(cx);
    }

    /// 真正提交点播。
    fn demand_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.range_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.submit_demand(cx);
    }

    /// 提交点播请求（不涉及窗口）。
    fn submit_demand(&mut self, cx: &mut Context<Self>) {
        let Some(media) = self.current_media().cloned() else {
            return;
        };
        let movie = media.kind.is_movie();
        let season_number = self.current_season();
        let (targets, force_replace) = if movie {
            // 电影没有季与集，整片就是一个目标。
            (Vec::new(), false)
        } else {
            let Some(season) = media.season(season_number) else {
                return;
            };
            // 没选具体集 = 全部已播，这是「点播全部已播」的主路径。
            let targets = demand_targets(&self.selection, &season.aired);
            if targets.is_empty() {
                return;
            }
            // 失败任务可能已经在本机留下了目标文件；不强制替换的话，宿主会把它们当作已入库而拒绝开始。
            let has_failed = targets
                .iter()
                .any(|episode| season.state_of(*episode) == EpisodeState::Failed);
            let targets = if has_failed {
                // 已入库的集继续沿用「已存在则跳过」的默认行为，只重下失败和还没入库的目标。
                targets
                    .into_iter()
                    .filter(|episode| season.state_of(*episode) != EpisodeState::InLibrary)
                    .collect()
            } else {
                targets
            };
            (targets, has_failed)
        };

        let Some(client) = self.client.clone() else {
            self.notice = Some("还没有连接宿主，无法提交点播".to_owned());
            cx.notify();
            return;
        };

        // 宿主单次最多接收 100 个集号，超出由客户端拆成多个任务。
        let chunks = if movie {
            vec![targets]
        } else {
            split_batches(&targets, DEMAND_BATCH)
        };
        let total = chunks.len();
        let title = media.title.clone();
        let kind = media.kind.to_api();
        let media_id = media.id.clone();
        let season_key = if movie {
            "movie".to_owned()
        } else {
            season_number.to_string()
        };
        let request_season = if movie { None } else { Some(season_number) };

        self.selection.clear();
        self.selection_error = None;
        self.demanding = Some(format!("正在提交 {total} 个任务…"));
        cx.notify();
        // 幂等键只保护同一次提交。用户再次点播同一集是一次新请求，必须换新键，
        // 否则宿主要么重放已经结束的旧任务，要么把它当成重复投递。
        let attempt = next_demand_attempt();

        cx.spawn(async move |this, cx| {
            let mut created: Vec<guyu_api::TaskRow> = Vec::new();
            let mut failure: Option<String> = None;

            for (index, chunk) in chunks.into_iter().enumerate() {
                let request = guyu_api::CreateTaskRequest {
                    media_id: Some(media_id.clone()),
                    title: title.clone(),
                    kind: Some(kind),
                    episodes: chunk,
                    season: request_season,
                    decision_strategy: None,
                    share_url: None,
                    decision_params: None,
                    force: force_replace,
                };
                // 同一次点播内的多批任务共用尝试号与批次序号；集号也必须进键，
                // 换一集或重新发起一次点播时宿主才会新建任务，而不是重放旧响应。
                let key = demand_idempotency_key(
                    &media_id,
                    &season_key,
                    &request.episodes,
                    index,
                    total,
                    &attempt,
                );
                match client.create_task(&request, Some(&key)).await {
                    Ok(row) => match client.start_task(&row.id).await {
                        Ok(started) => created.push(started),
                        Err(error) => {
                            failure = Some(format!("任务 {} 启动失败：{error}", row.id));
                            break;
                        }
                    },
                    Err(error) => {
                        failure = Some(format!("创建任务失败：{error}"));
                        break;
                    }
                }
            }

            this.update_in(cx, |app, window, cx| {
                app.demanding = None;
                match failure {
                    Some(message) => {
                        app.notice = Some(message);
                        // 已经建好的任务仍然展示出来，避免用户以为什么都没发生。
                        app.refresh_from_rows(&created, cx);
                    }
                    None => {
                        let count = created.len();
                        app.refresh_from_rows(&created, cx);
                        // 详情页点播也会让宿主的媒体快照变化（集状态、入库数），顺手刷新。
                        app.refresh_media_soon(cx);
                        app.navigate(Route::Runs, cx);
                        app.close_overlay(cx);
                        app.toast(
                            &if count > 1 {
                                format!("已提交 {count} 个任务连续点播")
                            } else {
                                "已开始点播".to_owned()
                            },
                            window,
                            cx,
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 把刚创建的任务并入界面数据：先替换对应运行，再重新聚合媒体。
    fn refresh_from_rows(&mut self, rows: &[guyu_api::TaskRow], cx: &mut Context<Self>) {
        if rows.is_empty() {
            cx.notify();
            return;
        }
        // 用返回的任务覆盖同 ID 的运行，其余保持不变。
        let replies = super::adapter::runs_from_tasks(rows);
        for run in replies {
            match self.runs.iter_mut().find(|existing| existing.id == run.id) {
                Some(existing) => *existing = run,
                None => self.runs.insert(0, run),
            }
        }
        self.bootstrap_data = false;
        cx.notify();
    }

    /// 打开追更设置弹层，把已有排期载入草稿。
    pub fn open_follow_dialog(
        &mut self,
        media_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.follow_draft = self.schedules.get(media_id).cloned().unwrap_or_default();
        let text = self.follow_draft.time.clone().unwrap_or_default();
        self.follow_time_input
            .update(cx, |state, cx| state.set_value(text, window, cx));
        self.overlay = Overlay::Follow(media_id.to_owned());
        cx.notify();
    }

    /// 在草稿里切换每周几；再次点同一天表示取消。
    pub fn set_follow_weekday(&mut self, weekday: &str, cx: &mut Context<Self>) {
        self.follow_draft.weekday = if self.follow_draft.weekday.as_deref() == Some(weekday) {
            None
        } else {
            Some(weekday.to_owned())
        };
        cx.notify();
    }

    /// 保存追更草稿并开启追更。播出时刻必须是 `HH:MM`。
    pub fn save_follow(&mut self, media_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.follow_time_input.read(cx).value().to_string();
        let time = raw.trim().to_owned();
        if !time.is_empty() && parse_clock(&time).is_none() {
            self.notice = Some("播出时刻需要形如 10:00".to_owned());
            cx.notify();
            return;
        }
        self.follow_draft.time = (!time.is_empty()).then_some(time);
        let schedule = self.follow_draft.clone();
        self.set_following(media_id, true, Some(schedule), cx);
        self.close_overlay(cx);
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// 取消追更并关闭弹层。
    pub fn unfollow(&mut self, media_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.set_following(media_id, false, None, cx);
        self.close_overlay(cx);
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// 切换追更。
    pub fn set_following(
        &mut self,
        media_id: &str,
        following: bool,
        schedule: Option<FollowSchedule>,
        cx: &mut Context<Self>,
    ) {
        if following {
            self.following.insert(media_id.to_owned());
            if let Some(schedule) = schedule {
                self.schedules.insert(media_id.to_owned(), schedule);
            }
        } else {
            self.following.remove(media_id);
            self.schedules.remove(media_id);
        }
        cx.notify();
    }

    /// 重试一条运行的失败分集。
    pub fn retry_run(&mut self, run_id: &str, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            self.notice = Some("还没有连接宿主，无法重试".to_owned());
            cx.notify();
            return;
        };

        let Some(run) = self.runs.iter_mut().find(|run| run.id == run_id) else {
            return;
        };
        run.status = RunStatus::Queued;
        run.progress = 0;
        run.step_label = "排队中".to_owned();
        run.message = "正在重新排队失败分集".to_owned();
        let id = run.id.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = client.retry_task(&id).await;
            this.update(cx, |app, cx| {
                match result {
                    Ok(row) => {
                        app.refresh_from_rows(&[row], cx);
                        app.notice = Some("已重新排队失败分集".to_owned());
                    }
                    Err(error) => {
                        app.notice = Some(format!("重试失败：{error}"));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 按当前默认方案把失败分集重新点播成一个新任务。
    ///
    /// 已创建的任务保存的是当时的方案快照，修改默认方案或扩展配置不会改写旧任务。
    /// 这个方法不改旧任务：它把失败的分集复制成一份新的点播请求，新任务会按当前方案执行；
    /// 旧任务及其日志、产物仍原样保留。缺少新方案所需授权时沿用普通点播的授权弹层。
    pub fn redemand_run(&mut self, run_id: &str, cx: &mut Context<Self>) {
        if self.demanding.is_some() {
            self.notice = Some("已有一次点播正在提交，请稍候".to_owned());
            cx.notify();
            return;
        }
        let action = PendingAction::Redemand(run_id.to_owned());
        if !self.ensure_authorized(action, cx) {
            return;
        }
        self.redemand_run_now(run_id, cx);
    }

    fn redemand_run_now(&mut self, run_id: &str, cx: &mut Context<Self>) {
        let Some(run) = self.run(run_id).cloned() else {
            return;
        };
        if !matches!(run.status, RunStatus::Failed | RunStatus::Partial) {
            self.notice = Some("只有失败的任务可以按当前方案重新点播".to_owned());
            cx.notify();
            return;
        }
        if self.demanding.is_some() {
            self.notice = Some("已有一次点播正在提交，请稍候".to_owned());
            cx.notify();
            return;
        }
        let Some(client) = self.client.clone() else {
            self.notice = Some("还没有连接宿主，无法重新点播".to_owned());
            cx.notify();
            return;
        };

        let movie = run.kind.is_movie();
        let failed = run.missing_episodes();
        let targets = if failed.is_empty() {
            run.episodes.clone()
        } else {
            failed
        };
        if !movie && targets.is_empty() {
            self.notice = Some("这条任务没有可重新点播的失败分集".to_owned());
            cx.notify();
            return;
        }
        let episodes = if movie { Vec::new() } else { targets.clone() };
        let request = guyu_api::CreateTaskRequest {
            media_id: (!run.media_id.is_empty()).then(|| run.media_id.clone()),
            title: run.title.clone(),
            kind: Some(run.kind.to_api()),
            episodes: episodes.clone(),
            season: (!movie).then_some(run.season),
            // 新任务按当前默认方案执行，不继承旧任务的策略覆盖。
            decision_strategy: None,
            share_url: None,
            decision_params: None,
            // 失败任务可能在本机留下同名成品；重新点播要替换它们，否则宿主会按已入库拒绝开始。
            force: true,
        };
        let key_media = if run.media_id.is_empty() {
            run.title.as_str()
        } else {
            run.media_id.as_str()
        };
        let season_key = if movie {
            "movie".to_owned()
        } else {
            run.season.to_string()
        };
        let key = demand_idempotency_key(
            key_media,
            &season_key,
            &episodes,
            0,
            1,
            &next_demand_attempt(),
        );

        self.demanding = Some("正在按当前方案重新提交…".to_owned());
        self.notice = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result: Result<guyu_api::TaskRow, guyu_client::ClientError> = async {
                let draft = client.create_task(&request, Some(&key)).await?;
                client.start_task(&draft.id).await
            }
            .await;
            this.update(cx, |app, cx| {
                app.demanding = None;
                match result {
                    Ok(started) => {
                        let task_id = started.id.clone();
                        app.refresh_from_rows(&[started], cx);
                        app.refresh_media_soon(cx);
                        app.navigate(Route::Runs, cx);
                        app.close_overlay(cx);
                        app.notice = Some(format!(
                            "已按当前方案创建并启动新任务 {task_id}；原任务保留为历史记录"
                        ));
                    }
                    Err(error) => {
                        app.notice = Some(format!("按当前方案重新点播失败：{error}"));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 确认候选并继续。
    /// 选用候选并让宿主继续执行。
    pub fn confirm_candidate(&mut self, run_id: &str, candidate_id: &str, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            self.notice = Some("还没有连接宿主，无法确认候选".to_owned());
            cx.notify();
            return;
        };
        let (run_id, candidate_id) = (run_id.to_owned(), candidate_id.to_owned());

        cx.spawn(async move |this, cx| {
            let result = client.confirm_candidate(&run_id, &candidate_id).await;
            this.update(cx, |app, cx| {
                match result {
                    Ok(row) => {
                        app.refresh_from_rows(&[row], cx);
                        app.notice = Some("已选用候选，继续执行".to_owned());
                    }
                    Err(error) => {
                        app.notice = Some(format!("确认候选失败：{error}"));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 输入变化后预查一次元数据（防抖 350ms），不创建任务。
    ///
    /// 打开扩展页并刷新数据。
    pub fn open_extensions(&mut self, cx: &mut Context<Self>) {
        self.navigate(Route::Extensions, cx);
        self.close_overlay(cx);
        self.reload_extensions(cx);
        cx.notify();
    }

    /// 打开设置页并读取宿主配置。
    pub fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.navigate(Route::Settings, cx);
        self.close_overlay(cx);
        self.reload_settings(cx);
        cx.notify();
    }

    /// 刷新已安装扩展与官方目录。
    pub fn reload_extensions(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        if self.extensions.loading {
            return;
        }
        self.extensions.loading = true;
        self.extensions.error = None;
        cx.notify();

        // 三个请求彼此独立且并发：官方目录要回源、常常慢到秒级，串行会让
        // 「已安装」跟着一起等；一条失败也只影响自己那一块。
        {
            let client = client.clone();
            cx.spawn(async move |this, cx| {
                let result = client.list_extensions(100, None).await;
                this.update(cx, |app, cx| {
                    match result {
                        Ok(page) => {
                            app.extensions.installed = page.items;
                            app.extensions.installed_error = None;
                            // 批准记录决定扩展能不能调用受控能力，装完就一起读。
                            app.load_grants(cx);
                            // 从授权弹层跳去配置时，配置保存后会重新读一次声明：
                            // 这时新地址才进入可批准范围，回到授权弹层继续。
                            if std::mem::take(&mut app.resume_after_reload) {
                                app.resume_pending(cx);
                            }
                        }
                        Err(error) => {
                            app.extensions.installed_error = Some(describe_client_error(&error));
                        }
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }

        {
            let client = client.clone();
            cx.spawn(async move |this, cx| {
                let result = client.list_store_extensions(100, None).await;
                this.update(cx, |app, cx| {
                    match result {
                        Ok(page) => {
                            app.extensions.store = page.items;
                            app.extensions.store_error = None;
                        }
                        Err(error) => {
                            app.extensions.store_error = Some(describe_client_error(&error));
                        }
                    }
                    // 目录是最后返回的那条：它落地后整页才算加载完。
                    app.extensions.loading = false;
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }

        // 建任务前的授权预检按宿主的默认方案走：方案里没有的扩展不会被调用，
        // 不能拿它们挡用户（例如没装进方案的 decider-ai）。
        cx.spawn(async move |this, cx| {
            let result = client.get_profile().await;
            this.update(cx, |app, cx| {
                match result {
                    Ok(profile) => {
                        app.extensions.pipeline = profile_extension_names(&profile);
                        app.extensions.pipeline_error = None;
                        app.profile = Some(profile);
                        app.profile_error = None;
                    }
                    Err(error) => {
                        app.extensions.pipeline.clear();
                        app.extensions.pipeline_error = Some(describe_client_error(&error));
                        app.profile = None;
                        app.profile_error = Some(describe_client_error(&error));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 从官方目录安装一个扩展。
    pub fn install_store_extension(
        &mut self,
        name: String,
        version: String,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.client.clone() else {
            return;
        };
        self.extensions.installing = Some(name.clone());
        self.extensions.error = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = client.install_store_extension(&name, &version, None).await;
            this.update(cx, |app, cx| {
                app.extensions.installing = None;
                match result {
                    Ok(installed) => {
                        app.notice =
                            Some(format!("已安装 {} {}", installed.name, installed.version));
                        app.reload_extensions(cx);
                    }
                    Err(error) => {
                        app.extensions.error = Some(describe_client_error(&error));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 选择本地压缩包并离线安装。
    ///
    /// 只在桌面端可用：浏览器版没有本地文件系统。读取文件在后台线程完成，
    /// 避免大包卡住界面；解析与校验仍由宿主做。
    #[cfg(not(target_arch = "wasm32"))]
    pub fn pick_package(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_kit::PathPromptOptions;

        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择扩展压缩包（.zip）".into()),
        });

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let bytes = std::fs::read(&path);
            this.update(cx, |app, cx| match bytes {
                Ok(bytes) => app.install_package_bytes(bytes, cx),
                Err(error) => {
                    app.extensions.error = Some(format!("读取压缩包失败：{error}"));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        let _ = window;
    }

    /// 浏览器端没有文件系统，离线安装不可用。
    #[cfg(target_arch = "wasm32")]
    pub fn pick_package(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.extensions.error = Some("浏览器版没有本地文件系统，请在桌面端离线安装".to_owned());
        cx.notify();
    }

    /// 离线安装：把选中的 zip 交给宿主解析与激活。
    pub fn install_package_bytes(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        self.extensions.installing = Some("离线包".to_owned());
        self.extensions.error = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = client.install_package(bytes).await;
            this.update(cx, |app, cx| {
                app.extensions.installing = None;
                match result {
                    Ok(installed) => {
                        app.notice = Some(format!(
                            "已离线安装 {}（内容摘要 {}）",
                            installed.name,
                            &installed.content_hash[..8.min(installed.content_hash.len())]
                        ));
                        app.reload_extensions(cx);
                    }
                    Err(error) => {
                        app.extensions.error = Some(describe_client_error(&error));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 打开扩展配置弹层，并读取当前生效值。
    ///
    /// 秘密字段只拿「是否已设置」，不回显原文；其它字段填入当前值，
    /// 用户改哪个就提交哪个。
    pub fn open_extension_config(
        &mut self,
        extension: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(declaration) = self
            .extensions
            .installed
            .iter()
            .find(|item| item.name == extension)
        else {
            self.notice = Some(format!("扩展 {extension} 不在已安装列表里"));
            cx.notify();
            return;
        };
        if declaration.config.is_empty() {
            self.notice = Some(format!("{} 没有可配置的字段", declaration.label));
            cx.notify();
            return;
        }

        let fields = declaration.config.clone();
        let label = declaration.label.clone();
        let mut inputs = std::collections::BTreeMap::new();
        let mut booleans = std::collections::BTreeMap::new();

        for field in &fields {
            match field.value_type {
                guyu_client::ConfigValueType::Bool => {
                    // 布尔字段用按钮切换，不给输入框；先按声明默认填。
                    let initial = field
                        .default
                        .as_ref()
                        .and_then(|value| value.as_bool())
                        .unwrap_or(false);
                    booleans.insert(field.key.clone(), initial);
                }
                _ => {
                    let placeholder = field
                        .placeholder
                        .clone()
                        .or_else(|| {
                            field.default.as_ref().map(|value| match value {
                                serde_json::Value::String(text) => text.clone(),
                                other => other.to_string(),
                            })
                        })
                        .unwrap_or_else(|| field.label.clone());
                    let state = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
                    inputs.insert(field.key.clone(), state);
                }
            }
        }

        self.extension_config = Some(ExtensionConfigEditor {
            extension: extension.clone(),
            label,
            fields,
            inputs,
            booleans,
            configured_secrets: std::collections::BTreeMap::new(),
            loading: true,
            saving: false,
            error: None,
        });
        self.overlay = Overlay::ExtensionConfig(extension.clone());
        cx.notify();

        let Some(client) = self.client.clone() else {
            if let Some(editor) = self.extension_config.as_mut() {
                editor.loading = false;
                editor.error = Some("还没有连接宿主".to_owned());
            }
            cx.notify();
            return;
        };

        cx.spawn(async move |this, cx| {
            let result = client.get_extension_config(&extension).await;
            this.update_in(cx, |app, window, cx| {
                let Some(editor) = app.extension_config.as_mut() else {
                    return;
                };
                if editor.extension != extension {
                    // 期间换了扩展，旧结果直接丢弃。
                    return;
                }
                editor.loading = false;
                match result {
                    Ok(status) => {
                        editor.configured_secrets = status.configured_secrets;
                        for field in editor.fields.clone() {
                            let key = &field.key;
                            match field.value_type {
                                guyu_client::ConfigValueType::Bool => {
                                    if let Some(flag) =
                                        status.values.get(key).and_then(|value| value.as_bool())
                                    {
                                        editor.booleans.insert(key.clone(), flag);
                                    }
                                }
                                guyu_client::ConfigValueType::Secret => {
                                    // 秘密字段永不回显，只记录是否已设置。
                                }
                                _ => {
                                    if let (Some(value), Some(input)) =
                                        (status.values.get(key), editor.inputs.get(key))
                                    {
                                        let text = match value {
                                            serde_json::Value::String(text) => text.clone(),
                                            other => other.to_string(),
                                        };
                                        input.update(cx, |state, cx| {
                                            state.set_value(text, window, cx)
                                        });
                                    }
                                }
                            }
                        }
                        editor.error = None;
                    }
                    Err(error) => {
                        editor.error = Some(describe_client_error(&error));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 执行扩展声明里的独立动作（如 `transfer-quark` 的开始/完成授权）。
    ///
    /// 结果里带链接时自动用系统浏览器打开，并把结果留在扩展页上，供「在浏览器
    /// 打开」「复制链接」再次使用。
    pub fn run_extension_action(&mut self, extension: &str, action: &str, cx: &mut Context<Self>) {
        if self.extensions.running_action.is_some() {
            return;
        }
        let Some(client) = self.client.clone() else {
            self.notice = Some("还没有连接宿主，无法执行扩展动作".to_owned());
            cx.notify();
            return;
        };

        let action_label = self
            .extensions
            .installed
            .iter()
            .find(|item| item.name == extension)
            .and_then(|item| item.actions.iter().find(|item| item.id == action))
            .map(|item| item.label.clone())
            .unwrap_or_else(|| action.to_owned());

        let extension_name = extension.to_owned();
        let action_id = action.to_owned();
        self.extensions.running_action = Some((extension_name.clone(), action_id.clone()));
        self.extensions.error = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = client
                .run_extension_action(&extension_name, &action_id)
                .await;
            this.update(cx, |app, cx| {
                app.extensions.running_action = None;
                match result {
                    Ok(text) => {
                        let url = first_url(&text);
                        if let Some(url) = url.as_deref() {
                            cx.open_url(url);
                        }
                        app.extensions.action_result = Some(ActionOutcome {
                            extension: extension_name.clone(),
                            action_label,
                            text,
                            url,
                        });
                    }
                    Err(error) => {
                        app.extensions.error = Some(describe_client_error(&error));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 把动作结果里的链接复制到剪贴板。
    pub fn copy_action_link(&mut self, cx: &mut Context<Self>) {
        let Some(url) = self
            .extensions
            .action_result
            .as_ref()
            .and_then(|result| result.url.clone())
        else {
            return;
        };
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(url.clone()));
        self.notice = Some("授权链接已复制".to_owned());
        cx.notify();
    }

    /// 保存扩展配置。
    ///
    /// 只提交用户动过的字段：留空的秘密字段保持原值，其它字段按类型转换。
    pub fn save_extension_config(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.extension_config.as_ref() else {
            return;
        };
        if editor.saving {
            return;
        }
        let Some(client) = self.client.clone() else {
            return;
        };

        let extension = editor.extension.clone();
        let mut values = serde_json::Map::new();
        let mut invalid: Option<String> = None;

        for field in &editor.fields {
            match field.value_type {
                guyu_client::ConfigValueType::Bool => {
                    if let Some(flag) = editor.booleans.get(&field.key) {
                        values.insert(field.key.clone(), serde_json::Value::Bool(*flag));
                    }
                }
                guyu_client::ConfigValueType::Secret => {
                    // 留空 = 保持原值；填了就替换。
                    let text = editor
                        .text_field(&field.key)
                        .map(|input| input.read(cx).value().trim().to_owned())
                        .unwrap_or_default();
                    if !text.is_empty() {
                        values.insert(field.key.clone(), serde_json::Value::String(text));
                    }
                }
                guyu_client::ConfigValueType::Number => {
                    let text = editor
                        .text_field(&field.key)
                        .map(|input| input.read(cx).value().trim().to_owned())
                        .unwrap_or_default();
                    if text.is_empty() {
                        continue;
                    }
                    match text.parse::<f64>() {
                        Ok(number) => {
                            values.insert(field.key.clone(), serde_json::json!(number));
                        }
                        Err(_) => {
                            invalid = Some(format!("{} 需要是数字", field.label));
                            break;
                        }
                    }
                }
                _ => {
                    let text = editor
                        .text_field(&field.key)
                        .map(|input| input.read(cx).value().trim().to_owned())
                        .unwrap_or_default();
                    if text.is_empty() {
                        // 空字符串提交为 null：清掉保存值，恢复默认。
                        values.insert(field.key.clone(), serde_json::Value::Null);
                    } else {
                        values.insert(field.key.clone(), serde_json::Value::String(text));
                    }
                }
            }
        }

        if let Some(message) = invalid {
            if let Some(editor) = self.extension_config.as_mut() {
                editor.error = Some(message);
            }
            cx.notify();
            return;
        }

        if let Some(editor) = self.extension_config.as_mut() {
            editor.saving = true;
            editor.error = None;
        }
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = client.patch_extension_config(&extension, &values).await;
            this.update(cx, |app, cx| {
                let Some(editor) = app.extension_config.as_mut() else {
                    return;
                };
                if editor.extension != extension {
                    return;
                }
                editor.saving = false;
                match result {
                    Ok(status) => {
                        let label = editor.label.clone();
                        editor.configured_secrets = status.configured_secrets;
                        editor.error = None;
                        app.notice = Some(format!("{label} 的配置已保存"));
                        app.close_overlay(cx);
                        app.extension_config = None;
                        // 地址类配置会成为 `http.fetch` 的可批准域名：保存后重新读声明，
                        // 授权弹层才能按新地址显示范围，否则批准永远被宿主判成空范围。
                        // 如果是从授权弹层跳过来配置的，读完声明后回到授权。
                        app.resume_after_reload = app.pending_action.is_some();
                        app.reload_extensions(cx);
                    }
                    Err(error) => {
                        editor.error = Some(describe_client_error(&error));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 读取所有已安装扩展的能力批准。
    ///
    /// 批准记录决定扩展能否调用受控能力（例如 `http.fetch`）。界面在调用扩展前
    /// 先用这份数据判断要不要拉起授权，避免「先失败再解释」。
    pub fn load_grants(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let extensions: Vec<String> = self
            .extensions
            .installed
            .iter()
            .filter(|extension| !extension.capabilities.is_empty())
            .map(|extension| extension.name.clone())
            .collect();
        if extensions.is_empty() {
            return;
        }

        cx.spawn(async move |this, cx| {
            let mut loaded: std::collections::BTreeMap<String, guyu_client::ExtensionGrants> =
                std::collections::BTreeMap::new();
            let mut failure: Option<String> = None;
            for extension in extensions {
                match client.get_extension_grants(&extension).await {
                    Ok(grants) => {
                        loaded.insert(extension, grants);
                    }
                    Err(error) => {
                        failure.get_or_insert_with(|| describe_client_error(&error));
                    }
                }
            }
            this.update(cx, |app, cx| {
                app.extensions.grants = loaded;
                app.extensions.grants_error = failure;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 扩展声明的能力是否全部已批准。
    pub fn is_extension_authorized(&self, extension: &str) -> bool {
        let Some(declaration) = self
            .extensions
            .installed
            .iter()
            .find(|item| item.name == extension)
        else {
            return false;
        };
        if declaration.capabilities.is_empty() {
            return true;
        }
        let Some(grants) = self.extensions.grants.get(extension) else {
            // 还没读到批准记录：不能断定已授权，按未授权处理让用户确认一次。
            return false;
        };
        declaration.capabilities.iter().all(|capability| {
            let Some(grant) = grants.get(&capability.id) else {
                return false;
            };
            if !grant.granted {
                return false;
            }
            if capability.id != CAP_HTTP_FETCH {
                return true;
            }
            // 只勾了「允许」却没给出任何域名时，宿主会按空范围拒绝，等于没批准；
            // 改了扩展地址后旧批准不覆盖新主机，也要重新确认一次。
            !grant.hosts.is_empty()
                && capability.hosts.iter().all(|host| {
                    grant
                        .hosts
                        .iter()
                        .any(|allowed| host_matches(host, allowed))
                })
        })
    }

    /// 找出某个授权范围里尚未授权的扩展。
    ///
    /// 只检查声明了能力的扩展；没有能力声明的扩展不需要授权。
    pub fn unauthorized_extensions(&self, scope: AuthorizeScope) -> Vec<String> {
        self.extensions
            .installed
            .iter()
            .filter(|extension| !extension.capabilities.is_empty())
            .filter(|extension| match &scope {
                AuthorizeScope::Metadata => is_metadata_extension(extension),
                AuthorizeScope::Extensions(names) => {
                    names.iter().any(|name| name == &extension.name)
                }
            })
            .map(|extension| extension.name.clone())
            .filter(|name| !self.is_extension_authorized(name))
            .collect()
    }

    /// 这次操作真正会调用的扩展，用来预检授权。
    ///
    /// 预查只调元数据扩展；建任务（用片名点播、详情页点播）按宿主的默认方案执行，
    /// 方案之外的扩展根本不会被调用——不能拿它们挡用户，例如没进方案的 decider-ai。
    pub fn authorize_scope(&self, action: PendingAction) -> AuthorizeScope {
        match action {
            PendingAction::SearchMedia | PendingAction::AddMedia => AuthorizeScope::Metadata,
            PendingAction::Demand | PendingAction::Redemand(_) => {
                AuthorizeScope::Extensions(self.extensions.pipeline.clone())
            }
        }
    }

    /// 调用扩展前确认授权；未授权时拉起授权弹层并挂起操作。
    ///
    /// 返回 `true` 表示已授权、可以继续；`false` 表示弹层已打开，等用户处理。
    pub fn ensure_authorized(&mut self, action: PendingAction, cx: &mut Context<Self>) -> bool {
        let pending = self.unauthorized_extensions(self.authorize_scope(action.clone()));
        let Some(extension) = pending.first().cloned() else {
            return true;
        };
        // 一次处理一个：批准完这个，`resume_pending` 会继续检查下一个。
        self.pending_action = Some(action);
        self.open_grants_dialog(&extension, cx);
        false
    }

    /// 打开能力授权弹层。
    pub fn open_grants_dialog(&mut self, extension: &str, cx: &mut Context<Self>) {
        let Some(declaration) = self
            .extensions
            .installed
            .iter()
            .find(|item| item.name == extension)
            .cloned()
        else {
            self.notice = Some(format!("扩展 {extension} 不在已安装列表里"));
            cx.notify();
            return;
        };
        if declaration.capabilities.is_empty() {
            self.notice = Some(format!("{} 不需要额外授权", declaration.label));
            cx.notify();
            return;
        }

        let saved = self
            .extensions
            .grants
            .get(extension)
            .cloned()
            .unwrap_or_default();
        // `http.fetch` 的批准范围可能来自扩展的地址配置；地址还没填时没有可批准的域名，
        // 这时先存成「不允许」，避免提交一个宿主一定会拒绝的空范围。
        let mut draft = guyu_client::ExtensionGrants::new();
        let mut blocked = false;
        for capability in &declaration.capabilities {
            let grantable = capability.id != CAP_HTTP_FETCH || !capability.hosts.is_empty();
            blocked |= !grantable;
            draft.insert(
                capability.id.clone(),
                guyu_client::Grant {
                    granted: grantable,
                    hosts: capability.hosts.clone(),
                },
            );
        }

        let url_fields: Vec<String> = declaration
            .config
            .iter()
            .filter(|field| field.value_type == guyu_client::ConfigValueType::Url)
            .map(|field| field.label.clone())
            .collect();

        self.grant_editor = Some(GrantEditor {
            extension: declaration.name.clone(),
            label: declaration.label.clone(),
            capabilities: declaration.capabilities.clone(),
            saved,
            draft,
            url_fields,
            blocked,
            saving: false,
            error: None,
        });
        self.overlay = Overlay::ExtensionGrants(declaration.name.clone());
        cx.notify();
    }

    /// 切换某个能力的勾选。
    pub fn toggle_grant(&mut self, capability: &str, cx: &mut Context<Self>) {
        let Some(editor) = self.grant_editor.as_mut() else {
            return;
        };
        // 没有可批准域名时不能把它勾成「允许」：宿主会按空范围拒绝。
        if !editor.is_grantable(capability) {
            return;
        }
        let granted = editor.is_selected(capability);
        if let Some(grant) = editor.draft.get_mut(capability) {
            grant.granted = !granted;
        } else if let Some(declared) = editor
            .capabilities
            .iter()
            .find(|request| request.id == capability)
        {
            editor.draft.insert(
                declared.id.clone(),
                guyu_client::Grant {
                    granted: true,
                    hosts: declared.hosts.clone(),
                },
            );
        }
        cx.notify();
    }

    /// 保存批准；成功后继续挂起的操作。
    pub fn save_grants(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.grant_editor.as_mut() else {
            return;
        };
        if editor.saving {
            return;
        }
        // 地址还没配置时不发请求：宿主会以 422「批准范围为空」拒绝，用户只会看到一串
        // 看不懂的错误，却仍然推进不了。
        if let Some(hint) = editor.blocked_hint() {
            editor.error = Some(hint);
            cx.notify();
            return;
        }
        editor.saving = true;
        editor.error = None;
        let extension = editor.extension.clone();
        let label = editor.label.clone();
        let grants = editor.draft.clone();
        cx.notify();

        let Some(client) = self.client.clone() else {
            if let Some(editor) = self.grant_editor.as_mut() {
                editor.saving = false;
                editor.error = Some("还没有连接宿主".to_owned());
            }
            cx.notify();
            return;
        };

        cx.spawn(async move |this, cx| {
            let result = client.put_extension_grants(&extension, &grants).await;
            this.update(cx, |app, cx| {
                match result {
                    Ok(saved) => {
                        app.extensions.grants.insert(extension.clone(), saved);
                        app.grant_editor = None;
                        app.close_overlay(cx);
                        app.notice = Some(format!("已更新 {label} 的能力授权"));
                        app.resume_pending(cx);
                    }
                    Err(error) => {
                        if let Some(editor) = app.grant_editor.as_mut() {
                            editor.saving = false;
                            editor.error = Some(describe_client_error(&error));
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 拒绝授权并放弃挂起的操作。
    pub fn decline_grants(&mut self, cx: &mut Context<Self>) {
        self.grant_editor = None;
        self.pending_action = None;
        self.close_overlay(cx);
        self.notice = Some("已取消授权，操作未执行".to_owned());
        cx.notify();
    }

    /// 继续挂起的操作。
    ///
    /// 还有别的扩展没授权时继续弹下一个；全部就绪后按操作类型重新发起。
    pub fn resume_pending(&mut self, cx: &mut Context<Self>) {
        let Some(action) = self.pending_action.clone() else {
            return;
        };
        let pending = self.unauthorized_extensions(self.authorize_scope(action.clone()));
        if let Some(extension) = pending.first().cloned() {
            self.open_grants_dialog(&extension, cx);
            return;
        }

        self.pending_action = None;
        match action {
            PendingAction::SearchMedia => self.schedule_search(cx),
            PendingAction::AddMedia => {
                if let Some(found) = self.pending_add.take() {
                    self.submit_add(found, cx);
                }
            }
            PendingAction::Demand => {
                // 授权弹层的上下文里没有窗口：先提交，输入框在下次同步时清空。
                self.demand_after_grants(cx);
            }
            PendingAction::Redemand(run_id) => self.redemand_run_now(&run_id, cx),
        }
    }

    /// 关闭扩展配置弹层。
    pub fn close_extension_config(&mut self, cx: &mut Context<Self>) {
        self.extension_config = None;
        self.close_overlay(cx);
        // 从授权弹层跳来配置又直接退出时，挂起的操作一并放弃。
        self.pending_action = None;
        self.resume_after_reload = false;
        cx.notify();
    }

    /// 授权弹层里「去配置」：关掉授权、打开该扩展的配置，挂起的操作保留。
    ///
    /// 保存配置后会重读声明并回到授权弹层，地址带来的域名这时才能被批准。
    pub fn configure_blocked_extension(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.grant_editor.as_ref() else {
            return;
        };
        let extension = editor.extension.clone();
        self.grant_editor = None;
        self.close_overlay(cx);
        self.open_extension_config(extension, window, cx);
    }

    /// 读取宿主配置。
    pub fn reload_settings(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        if self.settings.loading {
            return;
        }
        self.settings.loading = true;
        self.settings.error = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = client.get_config().await;
            this.update(cx, |app, cx| {
                app.settings.loading = false;
                match result {
                    Ok(config) => app.settings.config = Some(config),
                    Err(error) => app.settings.error = Some(describe_client_error(&error)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 选中搜索结果里的作品时执行的动作。
    ///
    /// 已在库的直接打开详情；没入库的先加入媒体库，再打开详情让用户挑季点播。
    /// 加入与点播是两步：媒体是主体，任务只是它下面的执行记录。
    pub fn activate_search_item(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.active_search_items().get(index).cloned() else {
            return;
        };
        match item {
            SearchItem::Open { media_id, .. } => self.open_media(&media_id, window, cx),
            SearchItem::Found { found, .. } => self.add_found_media(found, window, cx),
        }
    }

    /// 把数据源里的作品加入媒体库，成功后就地打开详情。
    ///
    /// 授权弹层批准后会回到这里继续：加入是独立动作，不能退回成再搜一次。
    fn add_found_media(
        &mut self,
        found: guyu_api::MediaFound,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_add = Some(found.clone());
        if !self.ensure_authorized(PendingAction::AddMedia, cx) {
            return;
        }
        self.submit_add(found, cx);
    }

    /// 真正提交「加入媒体库」。
    fn submit_add(&mut self, found: guyu_api::MediaFound, cx: &mut Context<Self>) {
        self.pending_add = None;
        let Some(client) = self.client.clone() else {
            self.notice = Some("还没有连接宿主，无法加入媒体库".to_owned());
            cx.notify();
            return;
        };
        let title = found.title.clone();
        let request = guyu_api::AddMediaRequest {
            source: found.media.source.clone(),
            kind: found.media.kind,
            external_id: found.media.external_id.clone(),
        };
        self.search_saving = Some(title.clone());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = client.add_media(&request).await;
            this.update_in(cx, |app, window, cx| {
                app.search_saving = None;
                match result {
                    Ok(media) => {
                        // 宿主刚返回的记录先落进本地快照：直接打开详情，不必等下一次列表刷新。
                        let media_id = media.id.clone();
                        app.apply_media_record(media, cx);
                        app.close_overlay(cx);
                        app.open_media(&media_id, window, cx);
                        app.refresh_media(cx);
                    }
                    Err(error) => {
                        app.notice =
                            Some(format!("加入媒体库失败：{}", describe_client_error(&error)));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 打开搜索台。
    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = Overlay::Search;
        self.query.clear();
        self.search_index = 0;
        self.search_input.update(cx, |state, cx| {
            state.set_value("", window, cx);
            // 打开即聚焦：用户点 ☰ 或按 ⌘K 之后可以直接打字。
            state.focus(window, cx);
        });
        cx.notify();
    }

    /// 把焦点放到搜索输入框。
    pub fn focus_search_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input
            .update(cx, |state, cx| state.focus(window, cx));
    }

    /// 打开独立搜索页。
    ///
    /// 与 [`StudioApp::open_search`] 的区别是这里不重置 query：从浮层的「查看全部
    /// 结果」跳过来时，用户已经输入的关键字必须保留，否则等于把搜索结果清空。
    pub fn open_search_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Route::Search, cx);
        self.search_index = 0;
        // 浮层与页面是同一个搜索的两层入口，同时出现会让人不知道哪层算当前结果。
        if !matches!(self.overlay, Overlay::None) {
            self.close_overlay(cx);
        }
        self.focus_search_input(window, cx);
        cx.notify();
    }

    /// 切换搜索页的类型筛选，并把选中项移回第一行。
    pub fn set_search_filter(&mut self, filter: LibraryFilter, cx: &mut Context<Self>) {
        if self.search_filter == filter {
            return;
        }
        self.search_filter = filter;
        self.search_index = 0;
        cx.notify();
    }

    /// 当前键盘操作的结果集合：浮层用完整搜索列表，搜索页用筛选后的连续列表。
    ///
    /// 两个入口共用 `search_index` 与 [`SearchItem`]，但页面下标建立在筛选结果上，
    /// 若仍按未筛选列表取项，上下移动停下的行和按 Enter 打开的行会不一致。
    fn active_search_items(&self) -> Vec<SearchItem> {
        if matches!(self.overlay, Overlay::Search) || !matches!(self.route, Route::Search) {
            self.search_items()
        } else {
            self.search_page_items()
        }
    }

    /// 搜索页的结果，按结构类型分成剧集与电影两组。
    ///
    /// 动画与综艺是题材筛选条件，不是结构类型，因此不单独成组：它们只是让
    /// 某一组里可见的作品变少。组内顺序沿用 [`StudioApp::search_items`]（先片库
    /// 命中、后数据源顺序），这样同一部作品在浮层和页面里的相对位置一致。
    pub fn search_groups(&self) -> Vec<SearchGroup> {
        let mut series: Vec<SearchItem> = Vec::new();
        let mut movies: Vec<SearchItem> = Vec::new();

        for item in self.search_items() {
            let (kind, visible) = match &item {
                SearchItem::Open { media_id, .. } => match self.media(media_id) {
                    Some(media) => (media.kind.to_api(), self.search_filter.matches(media)),
                    // 片库条目来自当前 media 快照；快照里已经没有的条目打不开，
                    // 与其渲染一行点了没反应的结果，不如不显示。
                    None => continue,
                },
                SearchItem::Found { found, .. } => {
                    (found.media.kind, self.search_filter.matches_found(found))
                }
            };
            if !visible {
                continue;
            }
            match kind {
                guyu_api::MediaKind::Series => series.push(item),
                guyu_api::MediaKind::Movie => movies.push(item),
            }
        }

        let mut groups = Vec::new();
        for (kind, items) in [
            (guyu_api::MediaKind::Series, series),
            (guyu_api::MediaKind::Movie, movies),
        ] {
            if !items.is_empty() {
                groups.push(SearchGroup { kind, items });
            }
        }
        groups
    }

    /// 搜索页的连续列表：跨组按下标移动与激活都用这一份。
    pub fn search_page_items(&self) -> Vec<SearchItem> {
        self.search_groups()
            .into_iter()
            .flat_map(|group| group.items)
            .collect()
    }

    /// 搜索框内容变化后的结果过滤。
    pub fn search_items(&self) -> Vec<SearchItem> {
        let query = self.query.trim().to_lowercase();

        // 片库命中排在最前：用户多半是在找已经有的片子。
        let mut items: Vec<SearchItem> = self
            .media
            .iter()
            .filter(|media| {
                query.is_empty()
                    || media.title.to_lowercase().contains(&query)
                    || media
                        .original_title
                        .as_deref()
                        .map(|title| title.to_lowercase().contains(&query))
                        .unwrap_or(false)
            })
            .take(if query.is_empty() { 5 } else { usize::MAX })
            .map(|media| SearchItem::Open {
                media_id: media.id.clone(),
                title: media.title.clone(),
                subtitle: media_subtitle(media),
                poster_url: media.poster_url.clone(),
                in_library: media.in_library,
                overview: media.overview.clone(),
            })
            .collect();

        // 数据源结果里已经在库的作品不再另起一行：上面那条片库条目就是它。
        for found in self.search_results() {
            if found.media_id.is_some() {
                continue;
            }
            items.push(SearchItem::Found {
                title: found.title.clone(),
                subtitle: found_subtitle(found),
                poster_url: found.poster_url.clone(),
                overview: found.overview.clone(),
                found: found.clone(),
            });
        }
        items
    }

    /// 数据源的搜索结果；没有结果时为空。
    pub fn search_results(&self) -> &[guyu_api::MediaFound] {
        match &self.search {
            SearchState::Ready(items) => items,
            _ => &[],
        }
    }

    /// 搜索结果里还没加入媒体库的数量。
    pub fn search_new_count(&self) -> usize {
        self.search_results()
            .iter()
            .filter(|found| found.media_id.is_none())
            .count()
    }

    /// 校验表单里的地址与 Key，返回 `(server, key, name)`。
    fn connect_inputs(&self, cx: &App) -> Result<(String, String, String), String> {
        let server = self.connect.server.read(cx).value().trim().to_owned();
        let key = self.connect.key.read(cx).value().trim().to_owned();
        let name = self.connect.name.read(cx).value().trim().to_owned();

        if server.is_empty() {
            return Err("请输入服务器地址".to_owned());
        }
        if !(server.starts_with("http://") || server.starts_with("https://")) {
            return Err("服务器地址需要以 http:// 或 https:// 开头".to_owned());
        }
        if key.is_empty() {
            return Err("请输入 API Key".to_owned());
        }
        Ok((server, key, name))
    }

    /// 测试连接：只验证地址与凭据，不进入主界面。
    pub fn test_connection(&mut self, cx: &mut Context<Self>) {
        if self.connect.busy.is_busy() {
            return;
        }
        let (server, key, _) = match self.connect_inputs(cx) {
            Ok(inputs) => inputs,
            Err(message) => {
                self.connect.status = Some(ConnectStatus { ok: false, message });
                self.connect.busy = ConnectBusy::Idle;
                cx.notify();
                return;
            }
        };

        self.connect.busy = ConnectBusy::Testing;
        self.connect.status = None;
        cx.notify();

        let client = match guyu_client::Client::new(&server, &key) {
            Ok(client) => client,
            Err(error) => {
                self.connect.busy = ConnectBusy::Idle;
                self.connect.status = Some(ConnectStatus {
                    ok: false,
                    message: format!("连接参数不合法：{error}"),
                });
                cx.notify();
                return;
            }
        };

        cx.spawn(async move |this, cx| {
            let result = client.list_tasks().await;
            this.update(cx, |app, cx| {
                app.connect.busy = ConnectBusy::Idle;
                app.connect.status = Some(match result {
                    Ok(tasks) => ConnectStatus {
                        ok: true,
                        message: format!("连接正常 · 宿主返回 {} 条任务", tasks.len()),
                    },
                    Err(error) => ConnectStatus {
                        ok: false,
                        message: format!("连接失败：{}", describe_client_error(&error)),
                    },
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 连接：验证通过后保存客户端并进入主界面。
    pub fn connect(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.connect.busy.is_busy() {
            return;
        }
        let (server, key, name) = match self.connect_inputs(cx) {
            Ok(inputs) => inputs,
            Err(message) => {
                self.connect.status = Some(ConnectStatus { ok: false, message });
                self.connect.busy = ConnectBusy::Idle;
                cx.notify();
                return;
            }
        };

        let client = match guyu_client::Client::new(&server, &key) {
            Ok(client) => client,
            Err(error) => {
                self.connect.status = Some(ConnectStatus {
                    ok: false,
                    message: format!("连接参数不合法：{error}"),
                });
                self.connect.busy = ConnectBusy::Idle;
                cx.notify();
                return;
            }
        };

        self.connect.busy = ConnectBusy::Connecting;
        self.connect.status = None;
        cx.notify();

        let display_name = if name.is_empty() {
            server.clone()
        } else {
            name
        };

        cx.spawn(async move |this, cx| {
            // 用一次真实请求确认宿主可达；失败留在登录页并保留输入。
            let result = async {
                let tasks = client.list_tasks().await?;
                // 媒体由宿主持有；取不到媒体就当作空片库，任务仍然显示。
                let media = client.list_media().await.unwrap_or_default();
                Ok::<_, guyu_client::ClientError>((tasks, media))
            }
            .await;

            this.update(cx, |app, cx| {
                app.connect.busy = ConnectBusy::Idle;
                match result {
                    Ok((tasks, media)) => {
                        app.connect.status = None;
                        // 先把连接结果落进状态与偏好，再在下一帧切窗口：
                        // 切窗口会关掉当前窗口，不能在渲染/更新的同一栈帧里做。
                        app.connected = true;
                        app.route = Route::Theater;
                        app.client = Some(client.clone());
                        app.connection = Some((display_name.clone(), server.clone()));
                        app.apply_snapshot(tasks.clone(), media.clone());
                        app.save_preferences(cx);
                        app.reload_extensions(cx);
                        app.pending_session = Some(SessionPayload {
                            client,
                            connection: (display_name, server),
                            tasks,
                            media,
                            bootstrap: true,
                        });
                    }
                    Err(error) => {
                        app.connect.status = Some(ConnectStatus {
                            ok: false,
                            message: format!("连接失败：{}", describe_client_error(&error)),
                        });
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 订阅宿主的任务事件流，把进度推给界面。
    ///
    /// 连接断开后不再自动重连：界面会把事件流状态标为断开，用户重新连接即可。
    /// 这条流只补丁已有运行，不新建运行，避免事件与列表数据打架。
    pub fn start_event_stream(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let generation = self.event_generation + 1;
        self.event_generation = generation;
        self.events_live = true;
        self.run_events.clear();

        cx.spawn(async move |this, cx| {
            let mut subscription = match client.subscribe_tasks().await {
                Ok(subscription) => subscription,
                Err(error) => {
                    this.update(cx, |app, cx| {
                        if app.event_generation == generation {
                            app.events_live = false;
                            app.notice = Some(format!("事件流连接失败：{error}"));
                            cx.notify();
                        }
                    })
                    .ok();
                    return;
                }
            };

            loop {
                match subscription.next().await {
                    Ok(event) => {
                        let applied = this
                            .update(cx, |app, cx| {
                                // 换过连接后，旧流的事件必须丢弃。
                                if app.event_generation != generation {
                                    return false;
                                }
                                // 进度事件（带传输字节/速率）是高频状态：它只更新进度条，
                                // 不该在「事件」列表里堆成一屏「下载第 5 集 · 157.9 MiB」。
                                // 里程碑才有记录价值：状态、步骤、分集结果、错误变了。
                                let previous_run =
                                    app.runs.iter().find(|run| run.id == event.task_id);
                                let previous = previous_run.map(|run| run.status);
                                let milestone = is_milestone(previous_run, &event);
                                let applied =
                                    super::adapter::apply_event_to_runs(&mut app.runs, &event);
                                if applied {
                                    super::adapter::apply_runs_to_media(&mut app.media, &app.runs);
                                    let entry = milestone
                                        .then(|| {
                                            app.runs.iter().find(|run| run.id == event.task_id).map(
                                                |run| {
                                                    let title = app
                                                        .media
                                                        .iter()
                                                        .find(|media| media.id == run.media_id)
                                                        .map(|media| media.title.clone())
                                                        .unwrap_or_else(|| "点播任务".to_owned());
                                                    RunEventEntry {
                                                        run_id: event.task_id.clone(),
                                                        title,
                                                        message: event
                                                            .message
                                                            .clone()
                                                            .or_else(|| event.error.clone())
                                                            .unwrap_or_else(|| {
                                                                run.status.label().to_owned()
                                                            }),
                                                        at: if run.updated_at.is_empty() {
                                                            "—".to_owned()
                                                        } else {
                                                            run.updated_at.clone()
                                                        },
                                                        status: run.status,
                                                    }
                                                },
                                            )
                                        })
                                        .flatten();
                                    if let Some(entry) = entry {
                                        app.run_events.insert(0, entry);
                                        app.run_events.truncate(30);
                                    }
                                    let status = app
                                        .runs
                                        .iter()
                                        .find(|run| run.id == event.task_id)
                                        .map(|run| run.status);
                                    // 只在状态真正变化时提示，避免每个进度事件都弹一条。
                                    if status != previous {
                                        if let Some(status) = status {
                                            let title = app
                                                .runs
                                                .iter()
                                                .find(|run| run.id == event.task_id)
                                                .and_then(|run| {
                                                    app.media
                                                        .iter()
                                                        .find(|media| media.id == run.media_id)
                                                        .map(|media| media.title.clone())
                                                })
                                                .unwrap_or_else(|| "点播任务".to_owned());
                                            app.announce_task(&event.task_id, &title, status, cx);
                                        }
                                    }
                                    cx.notify();
                                }
                                true
                            })
                            .unwrap_or(false);
                        if !applied {
                            return;
                        }
                    }
                    Err(_) => {
                        this.update(cx, |app, cx| {
                            if app.event_generation == generation {
                                app.events_live = false;
                                cx.notify();
                            }
                        })
                        .ok();
                        return;
                    }
                }
            }
        })
        .detach();
    }

    /// 后台任务进入需要用户知道的状态时提示。
    ///
    /// 窗口在前台只走应用内提示条；窗口不在前台时，只有紧急状态（等待选择、
    /// 失败、部分完成）才发系统通知，完成这类不紧急的仍然只在应用内显示。
    pub fn announce_task(
        &mut self,
        task_id: &str,
        title: &str,
        status: RunStatus,
        cx: &mut Context<Self>,
    ) {
        let (summary, body, urgent) = match status {
            RunStatus::Parked => (
                format!("《{title}》等待选择"),
                "有新的候选需要你决定".to_owned(),
                true,
            ),
            RunStatus::Failed => (
                format!("《{title}》执行失败"),
                "在「运行」里查看失败原因".to_owned(),
                true,
            ),
            RunStatus::Partial => (
                format!("《{title}》部分完成"),
                "有集失败，在「运行」里查看".to_owned(),
                true,
            ),
            RunStatus::Done => (
                format!("《{title}》入库完成"),
                "目标集已全部入库".to_owned(),
                false,
            ),
            _ => return,
        };

        self.notice = Some(format!("{summary}：{body}"));
        if !self.window_active && urgent {
            super::notifications::system(cx, &format!("guyu-task-{task_id}"), &summary, &body);
        }
        cx.notify();
    }

    /// 载入演示数据。
    ///
    /// 只给测试与 `GUYU_STUDIO_DEMO` 使用：正常启动从空开始，只显示宿主真实数据。
    pub fn load_demo_data(&mut self) {
        self.media = fixtures::media();
        self.runs = fixtures::runs();
        self.bootstrap_data = false;
        self.run_events = self
            .runs
            .iter()
            .take(6)
            .map(|run| RunEventEntry {
                run_id: run.id.clone(),
                title: self
                    .media
                    .iter()
                    .find(|media| media.id == run.media_id)
                    .map(|media| media.title.clone())
                    .unwrap_or_else(|| "点播任务".to_owned()),
                message: if run.message.is_empty() {
                    run.status.label().to_owned()
                } else {
                    run.message.clone()
                },
                at: run.updated_at.clone(),
                status: run.status,
            })
            .collect();

        self.following.insert("m1".to_owned());
        self.following.insert("m6".to_owned());
        self.schedules.insert(
            "m1".to_owned(),
            FollowSchedule {
                weekday: Some("三".to_owned()),
                time: Some("18:00".to_owned()),
            },
        );
    }

    /// 方案步骤上移/下移。越界或没有方案时不做任何事。
    pub fn move_profile_step(&mut self, index: usize, delta: isize) {
        let Some(profile) = self.profile.as_mut() else {
            return;
        };
        let Some(target) = index.checked_add_signed(delta) else {
            return;
        };
        if target >= profile.steps.len() {
            return;
        }
        profile.steps.swap(index, target);
        self.profile_error = None;
    }

    /// 把步骤从 `from` 拖到 `to`（`to` 是插入位置）。
    pub fn move_profile_step_to(&mut self, from: usize, to: usize) {
        let Some(profile) = self.profile.as_mut() else {
            return;
        };
        if from >= profile.steps.len() || from == to {
            return;
        }
        let step = profile.steps.remove(from);
        let target = to.min(profile.steps.len());
        profile.steps.insert(target, step);
        self.profile_error = None;
    }

    /// 删除方案步骤。
    pub fn remove_profile_step(&mut self, index: usize) {
        if let Some(profile) = self.profile.as_mut()
            && index < profile.steps.len()
        {
            profile.steps.remove(index);
            self.profile_error = None;
        }
    }

    /// 在方案末尾追加一个扩展步骤。
    pub fn add_profile_step(&mut self, extension: String) {
        if let Some(profile) = self.profile.as_mut() {
            profile
                .steps
                .push(guyu_api::ProfileStep::Extension(extension));
            self.profile_error = None;
        }
    }

    /// 保存默认方案。宿主会校验扩展存在性与端口兼容性。
    pub fn save_profile(&mut self, cx: &mut Context<Self>) {
        if let Some(profile) = self.profile.as_mut() {
            let name = self.profile_name_input.read(cx).value().trim().to_owned();
            if !name.is_empty() {
                profile.name = name;
            }
        }
        let Some(client) = self.client.clone() else {
            self.profile_error = Some("还没有连接宿主，保存方案需要先连接。".to_owned());
            cx.notify();
            return;
        };
        let Some(profile) = self.profile.clone() else {
            self.profile_error = Some("还没有读到宿主方案。".to_owned());
            cx.notify();
            return;
        };
        if profile.name.trim().is_empty() {
            self.profile_error = Some("方案名不能为空。".to_owned());
            cx.notify();
            return;
        }
        if profile.steps.is_empty() {
            self.profile_error = Some("方案至少要有一个步骤。".to_owned());
            cx.notify();
            return;
        }

        self.profile_saving = true;
        self.profile_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = client.put_profile(&profile).await;
            this.update(cx, |app, cx| {
                app.profile_saving = false;
                match result {
                    Ok(saved) => {
                        app.extensions.pipeline = profile_extension_names(&saved);
                        app.extensions.pipeline_error = None;
                        app.profile = Some(saved);
                        app.profile_error = None;
                        app.notice = Some("方案已保存".to_owned());
                    }
                    Err(error) => {
                        app.profile_error = Some(describe_client_error(&error));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 用宿主返回的任务替换界面数据。
    ///
    /// 宿主还没有媒体实体，这里先把任务聚合成媒体；等 `/api/v1/media/*` 就绪后
    /// 只换这一处数据源。
    pub fn apply_snapshot(
        &mut self,
        tasks: Vec<guyu_api::TaskRow>,
        media: Vec<guyu_api::MediaRecord>,
    ) {
        self.runs = super::adapter::runs_from_tasks(&tasks);
        self.media = super::adapter::media_from_records(&media);
        super::adapter::apply_runs_to_media(&mut self.media, &self.runs);
        self.bootstrap_data = self.media.is_empty() && self.runs.is_empty();
        // 片库变短时主视觉下标要跟着收回，否则会停在越界位置。
        self.hero_index = self.hero_index.min(self.media.len().saturating_sub(1));
        self.host_tasks = tasks;
        self.host_media = media;
    }

    /// 重新从宿主读取媒体，用于元数据刷新后同步集数。
    /// 用一条宿主媒体记录更新本地快照：已存在就替换，不存在就按标题插入。
    ///
    /// 加入媒体库之后宿主已经返回了完整记录，先用它打开详情，避免多等一次列表请求。
    pub fn apply_media_record(&mut self, record: guyu_api::MediaRecord, cx: &mut Context<Self>) {
        let view = super::adapter::media_from_record(&record);
        let id = view.id.clone();
        match self.media.iter_mut().find(|entry| entry.id == id) {
            Some(entry) => *entry = view,
            None => {
                self.media.push(view);
                self.media
                    .sort_by(|left, right| left.title.cmp(&right.title));
            }
        }
        self.host_media.retain(|entry| entry.id != id);
        self.host_media.push(record);
        super::adapter::apply_runs_to_media(&mut self.media, &self.runs);
        cx.notify();
    }

    /// 重新读一次片库，并用运行记录补上集状态。
    pub fn refresh_media(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let Ok(media) = client.list_media().await else {
                return;
            };
            this.update(cx, |app, cx| {
                app.media = super::adapter::media_from_records(&media);
                super::adapter::apply_runs_to_media(&mut app.media, &app.runs);
                app.host_media = media;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 建完任务后立刻读一次媒体，并稍后再补一次。
    ///
    /// 宿主对草稿的元数据查询是异步的：创建请求返回时媒体可能还没聚合出来，
    /// 只读一次会漏掉新片子，因此隔 1.5 秒再补一次。
    pub fn refresh_media_soon(&mut self, cx: &mut Context<Self>) {
        self.refresh_media(cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1500))
                .await;
            this.update(cx, |app, cx| app.refresh_media(cx)).ok();
        })
        .detach();
    }

    /// 处理搜索命令：已打开则收起，未打开则打开。
    pub fn handle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.overlay, Overlay::Search) {
            self.close_overlay(cx);
        } else {
            self.open_search(window, cx);
        }
        cx.notify();
    }

    /// 在搜索台里移动选中项。
    pub fn move_search(&mut self, delta: isize, cx: &mut Context<Self>) {
        if !matches!(self.overlay, Overlay::Search) && !matches!(self.route, Route::Search) {
            return;
        }
        let count = self.active_search_items().len();
        if count == 0 {
            return;
        }
        let next = self.search_index as isize + delta;
        self.search_index = next.rem_euclid(count as isize) as usize;
        cx.notify();
    }

    /// 输入变化后在数据源里搜一次作品。
    ///
    /// 调扩展前先确认授权：没授权就拉起授权弹层，批准后自动继续。
    pub fn schedule_search(&mut self, cx: &mut Context<Self>) {
        if !self.ensure_authorized(PendingAction::SearchMedia, cx) {
            return;
        }
        self.schedule_search_now(cx);
    }

    /// 真正发起搜索。
    fn schedule_search_now(&mut self, cx: &mut Context<Self>) {
        let query = self.query.trim().to_owned();
        let generation = self.search_generation + 1;
        self.search_generation = generation;

        if query.is_empty() {
            self.search = SearchState::Idle;
            cx.notify();
            return;
        }
        let Some(client) = self.client.clone() else {
            self.search = SearchState::Idle;
            cx.notify();
            return;
        };

        self.search = SearchState::Loading;
        cx.notify();

        cx.spawn(async move |this, cx| {
            // 防抖：连续输入时只有最后一次真正发出请求。
            cx.background_executor()
                .timer(std::time::Duration::from_millis(350))
                .await;

            let result = client.search_media(&query).await;
            this.update(cx, |app, cx| {
                if app.search_generation != generation {
                    return;
                }
                app.search = match result {
                    Ok(page) => SearchState::Ready(page.items),
                    Err(error) => SearchState::Failed(describe_client_error(&error)),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 激活搜索台的某一项；鼠标点击与键盘 Enter 走同一条路径。
    ///
    /// 搜索页与浮层共用这个入口：页面上的行按筛选后的连续下标提交，浮层按完整
    /// 列表下标提交，区别由 [`StudioApp::active_search_items`] 决定。
    pub fn activate_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.overlay, Overlay::Search) && !matches!(self.route, Route::Search) {
            return;
        }
        self.activate_search_item(self.search_index, window, cx);
    }

    /// 当前是否停在运行页，供测试断言动作结果。
    pub fn routes_to_runs(&self) -> bool {
        matches!(self.route, Route::Runs)
    }

    /// 全选当前季已播的集。
    pub fn select_all_aired(&mut self, cx: &mut Context<Self>) {
        let Some(media) = self.current_media() else {
            return;
        };
        let season_number = self.current_season();
        let Some(season) = media.season(season_number) else {
            return;
        };
        self.selection = season.aired.iter().copied().collect();
        self.last_episode = None;
        self.selection_error = None;
        cx.notify();
    }

    /// 清空当前选择。
    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.selection.clear();
        self.last_episode = None;
        self.selection_error = None;
        cx.notify();
    }

    /// 在默认浏览器里打开 Jellyfin。
    ///
    /// 宿主目前不提供 Jellyfin 地址，这里打开当前连接地址并提示用户到设置里配置；
    /// 拿到宿主配置后应改成读真实地址。
    pub fn open_in_jellyfin(&mut self, cx: &mut Context<Self>) {
        let Some((_, server)) = self.connection.clone() else {
            self.notice = Some("还没有连接宿主".to_owned());
            cx.notify();
            return;
        };
        // Jellyfin 与宿主同机部署时通常在同主机的 8096 端口；先打开宿主地址所在的
        // 主机名，用户可以在浏览器里改端口。真正的地址要等宿主配置接口。
        let target = server
            .trim_end_matches('/')
            .rsplit_once(':')
            .map(|(host, _)| format!("{host}:8096"))
            .unwrap_or(server);
        cx.open_url(&target);
        self.notice = Some(format!("已在浏览器打开 {target}"));
        cx.notify();
    }

    /// 关闭当前浮层，并保留一份快照播 160ms 退场动画。
    pub fn close_overlay(&mut self, cx: &mut Context<Self>) {
        if matches!(self.overlay, Overlay::None) {
            return;
        }
        self.closing_overlay = Some(self.overlay.clone());
        self.overlay = Overlay::None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(160))
                .await;
            this.update(cx, |app, cx| {
                app.closing_overlay = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 收起浮层；没有浮层时退回剧场。纯状态转移，不碰窗口，便于单测覆盖。
    pub fn dismiss_layer(&mut self) -> bool {
        if !matches!(self.overlay, Overlay::None) {
            self.overlay = Overlay::None;
            return true;
        }
        if !matches!(self.route, Route::Theater) {
            self.route = Route::Theater;
            return true;
        }
        false
    }

    /// 关闭最上层浮层，并把焦点还给根视图。
    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.overlay, Overlay::None) {
            self.close_overlay(cx);
            self.focus_handle.focus(window, cx);
            return;
        }
        if self.notice.is_some() {
            self.dismiss_notice(cx);
            self.focus_handle.focus(window, cx);
            return;
        }
        let dismissed_layer = self.dismiss_layer();
        if dismissed_layer {
            self.focus_handle.focus(window, cx);
        }
        cx.notify();
    }

    /// 显示一条短提示。首版只记录到状态，界面在底部状态栏展示。
    pub fn toast(&mut self, message: &str, _window: &mut Window, cx: &mut Context<Self>) {
        let message = message.to_owned();
        self.notice = Some(message.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(5))
                .await;
            this.update(cx, |app, cx| {
                if app.notice.as_deref() == Some(message.as_str()) {
                    app.dismiss_notice(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// 关闭提示条，并保留 120ms 播退场动画。
    pub fn dismiss_notice(&mut self, cx: &mut Context<Self>) {
        let Some(message) = self.notice.take() else {
            return;
        };
        self.closing_notice = Some(message);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(120))
                .await;
            this.update(cx, |app, cx| {
                app.closing_notice = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// 把登录窗口换成主界面窗口。
///
/// 桌面端新开一个按主界面尺寸居中的窗口，等它真正打开后再关掉登录窗口：GPUI 只提供
/// `resize`，没有移动窗口的接口，原地放大后位置仍停在登录窗左上角，右侧会顶出屏幕。
/// 关闭顺序也不能反：GPUI 在最后一个窗口关闭时直接退出进程，先关登录窗口会让新窗口
/// 来不及打开，看起来就是闪退。
/// 浏览器端只有一个画布，原地 resize 即可。
///
/// 由 `StudioApp` 的 `Render` 实现在下一帧调用：关闭当前窗口不能发生在正在更新的同一帧里。
pub fn switch_to_main_window(
    cx: &mut Context<StudioApp>,
    window: &mut Window,
    session: SessionPayload,
) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let login_window = window.window_handle();
        let opening = super::open_app_window(cx, session);
        // 新窗口异步打开：等它建好再关登录窗口，否则「最后一个窗口关闭」会让进程直接退出。
        cx.spawn(async move |this, cx| {
            match opening.await {
                Ok(()) => {
                    if let Err(error) =
                        login_window.update(cx, |_, window, _| window.remove_window())
                    {
                        // 登录窗口已经被用户关掉时无法再关一次；主界面已经开着，不影响使用。
                        tracing::warn!(%error, "关闭登录窗口失败");
                    }
                }
                Err(error) => {
                    this.update(cx, |app, cx| {
                        // 主窗口没开起来：留在登录页，把会话状态退回去，用户可以直接重试。
                        app.connected = false;
                        app.client = None;
                        app.connection = None;
                        app.connect.status = Some(ConnectStatus {
                            ok: false,
                            message: format!("打开主界面失败：{error}"),
                        });
                        cx.notify();
                    })
                    .ok();
                }
            }
        })
        .detach();
    }
    #[cfg(target_arch = "wasm32")]
    {
        let (width, height) = super::login::app_window_size(super::platform::Platform::current());
        window.resize(gpui_kit::size(gpui_kit::px(width), gpui_kit::px(height)));
        let _ = session;
    }
}

/// 登录成功后带进主窗口的会话数据。
///
/// 主界面窗口是新开的（见 [`super::open_app_window`]），因此连接结果要跨窗口传过去。
pub struct SessionPayload {
    /// 已构造好的宿主客户端。
    pub client: guyu_client::Client,
    /// 展示名与宿主地址。
    pub connection: (String, String),
    /// 连接时读到的任务。
    pub tasks: Vec<guyu_api::TaskRow>,
    /// 连接时读到的媒体。
    pub media: Vec<guyu_api::MediaRecord>,
    /// 是否在打开主窗口后立刻拉起事件流与扩展列表。
    ///
    /// 这些调用会立即发起网络请求；只验证窗口切换的场景把它关掉。
    pub bootstrap: bool,
}

/// 扩展配置的编辑状态。
///
/// 秘密字段不回显原文：宿主只告诉我们「是否已设置」，输入框留空表示保持不变。
pub struct ExtensionConfigEditor {
    /// 正在配置的扩展名。
    pub extension: String,
    /// 展示用的扩展名。
    pub label: String,
    /// 声明的字段，顺序即渲染顺序。
    pub fields: Vec<guyu_client::ConfigField>,
    /// 文本类字段的输入状态，键是配置键。
    pub inputs: std::collections::BTreeMap<String, Entity<InputState>>,
    /// 布尔字段的当前值。
    pub booleans: std::collections::BTreeMap<String, bool>,
    /// 秘密字段是否已有生效值。
    pub configured_secrets: std::collections::BTreeMap<String, bool>,
    /// 是否正在读取当前配置。
    pub loading: bool,
    /// 是否正在保存。
    pub saving: bool,
    /// 读取或保存失败的原因。
    pub error: Option<String>,
}

impl ExtensionConfigEditor {
    /// 字段是否有可编辑的输入框（布尔与枚举走按钮）。
    pub fn text_field(&self, key: &str) -> Option<&Entity<InputState>> {
        self.inputs.get(key)
    }
}

/// 搜索页的一组结果：同一结构类型（剧集或电影）的作品。
#[derive(Clone, Debug, PartialEq)]
pub struct SearchGroup {
    /// 结构类型，决定组标题。
    pub kind: guyu_api::MediaKind,
    /// 组内作品，顺序与搜索列表一致。
    pub items: Vec<SearchItem>,
}

impl SearchGroup {
    /// 组标题：剧集 / 电影。
    pub fn label(&self) -> &'static str {
        media_kind_label(self.kind)
    }

    /// 组内结果数量。
    pub fn count(&self) -> usize {
        self.items.len()
    }

    /// 稳定的组标识，用于元素 ID 与无障碍列表名。
    pub fn id(&self) -> &'static str {
        match self.kind {
            guyu_api::MediaKind::Series => "series",
            guyu_api::MediaKind::Movie => "movie",
        }
    }
}

/// 搜索台里的一条结果。键盘与鼠标走同一个入口。
///
/// 片库已有作品与数据源新作品是两种对象，因此分两类而不是混成一行文字：
/// 一类打开详情，一类先加入媒体库再打开详情。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchItem {
    /// 打开片库里已有的媒体。
    Open {
        /// 媒体 ID。
        media_id: String,
        /// 标题，作为可访问名的主干。
        title: String,
        /// 副标题：原名、年份、类型。
        subtitle: String,
        /// 海报地址；没有元数据或数据源没给图时为空。
        poster_url: Option<String>,
        /// 是否已经有集入库；用来在读屏名称里标「已入库」还是「在剧场」。
        in_library: bool,
        /// 简介；列表里截断成一行。
        overview: Option<String>,
    },
    /// 数据源里还没加入媒体库的作品。
    Found {
        /// 标题，作为可访问名的主干。
        title: String,
        /// 副标题：类型、分类、年份。
        subtitle: String,
        /// 海报地址。
        poster_url: Option<String>,
        /// 简介；列表里截断成一行。
        overview: Option<String>,
        /// 数据源里的作品本体，加入媒体库时原样提交。
        found: guyu_api::MediaFound,
    },
}

impl SearchItem {
    /// 读屏用的一句话名称。
    pub fn accessible_label(&self) -> String {
        match self {
            Self::Open {
                title, in_library, ..
            } => format!("打开 {title}（{}）", Self::open_badge(*in_library)),
            // 同名片子可能有好几部：把类型与年份写进名字，读屏才能区分。
            Self::Found {
                title, subtitle, ..
            } => format!("加入媒体库 {title}（{subtitle}）"),
        }
    }

    /// 片库条目上的标识：已经有集入库时是「已入库」，否则「在剧场」。
    pub fn open_badge(in_library: bool) -> &'static str {
        if in_library { "已入库" } else { "在剧场" }
    }

    /// 副标题，作为可访问描述。
    pub fn subtitle(&self) -> &str {
        match self {
            Self::Open { subtitle, .. } | Self::Found { subtitle, .. } => subtitle,
        }
    }

    /// 作品标题，两种结果共用同一个读取入口。
    pub fn title(&self) -> &str {
        match self {
            Self::Open { title, .. } | Self::Found { title, .. } => title,
        }
    }

    /// 简介；没有时为空。列表里截断成一行显示。
    pub fn overview(&self) -> Option<&str> {
        match self {
            Self::Open { overview, .. } | Self::Found { overview, .. } => overview.as_deref(),
        }
    }

    /// 海报地址；列表里有图时按图显示，否则退回首字占位。
    pub fn poster_url(&self) -> Option<&str> {
        match self {
            Self::Open { poster_url, .. } | Self::Found { poster_url, .. } => poster_url.as_deref(),
        }
    }

    /// 稳定的元素 ID。
    pub fn element_id(&self) -> String {
        match self {
            Self::Open { media_id, .. } => format!("search-open-{media_id}"),
            Self::Found { found, .. } => format!(
                "search-found-{}-{}-{}",
                found.media.source,
                found.media.kind.as_str(),
                found.media.external_id
            ),
        }
    }
}

/// 扩展能力授权弹层的数据。
pub struct GrantEditor {
    /// 扩展名。
    pub extension: String,
    /// 展示名。
    pub label: String,
    /// 扩展声明申请的能力。
    pub capabilities: Vec<guyu_client::CapabilityRequest>,
    /// 已保存的批准，作为「当前状态」展示。
    pub saved: guyu_client::ExtensionGrants,
    /// 本次勾选的批准；保存时整体替换。
    pub draft: guyu_client::ExtensionGrants,
    /// 声明里的地址类配置名，用来提示用户先填哪一项。
    pub url_fields: Vec<String>,
    /// 是否有 `http.fetch` 还没有可批准的域名（扩展地址没配置）。
    pub blocked: bool,
    /// 是否正在保存。
    pub saving: bool,
    /// 保存失败的原因。
    pub error: Option<String>,
}

impl GrantEditor {
    /// 某个能力本次是否被勾选。
    pub fn is_selected(&self, capability: &str) -> bool {
        self.draft
            .get(capability)
            .is_some_and(|grant| grant.granted)
    }

    /// 某个能力是否已经保存过批准。
    pub fn is_saved(&self, capability: &str) -> bool {
        self.saved
            .get(capability)
            .is_some_and(|grant| grant.granted)
    }

    /// 某个能力当前能不能勾成「允许」：`http.fetch` 必须有可访问域名。
    pub fn is_grantable(&self, capability: &str) -> bool {
        if capability != CAP_HTTP_FETCH {
            return true;
        }
        self.capabilities
            .iter()
            .find(|request| request.id == capability)
            .is_some_and(|request| !request.hosts.is_empty())
    }

    /// 需要先配置地址的提示；没有这种情况时返回 `None`。
    pub fn blocked_hint(&self) -> Option<String> {
        if !self.blocked {
            return None;
        }
        let field = if self.url_fields.is_empty() {
            "扩展地址".to_owned()
        } else {
            self.url_fields
                .iter()
                .map(|label| format!("「{label}」"))
                .collect::<Vec<_>>()
                .join("、")
        };
        Some(format!(
            "{} 的访问范围来自{field}：点「去配置」填写并保存，保存后会自动回到这里授权。",
            self.label
        ))
    }
}

/// 授权预检要覆盖的扩展范围。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthorizeScope {
    /// 只覆盖元数据扩展：宿主预查也只调用这类扩展。
    Metadata,
    /// 只覆盖这些扩展名：宿主建任务时真正会执行的默认方案步骤。
    Extensions(Vec<String>),
}

/// 等用户授权之后要继续执行的操作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingAction {
    /// 在数据源里搜索作品。
    SearchMedia,
    /// 把选中的数据源作品加入媒体库。
    AddMedia,
    /// 剧集详情页点播。
    Demand,
    /// 按当前默认方案重新点播一条失败运行（保存它的任务 ID）。
    Redemand(String),
}

/// 扩展页的数据。
#[derive(Default)]
pub struct ExtensionsView {
    /// 已安装并在内存中激活的扩展。
    pub installed: Vec<guyu_client::ExtensionDeclaration>,
    /// 官方目录里可安装的扩展。
    pub store: Vec<guyu_client::StoreExtension>,
    /// 正在安装的扩展名；为空表示空闲。
    pub installing: Option<String>,
    /// 是否正在读取列表。
    pub loading: bool,
    /// 读取已安装列表失败的原因。
    pub installed_error: Option<String>,
    /// 读取官方目录失败的原因（离线或镜像不可用）。
    pub store_error: Option<String>,
    /// 安装操作的错误。
    pub error: Option<String>,
    /// 各扩展已保存的能力批准；键是扩展名。
    pub grants: std::collections::BTreeMap<String, guyu_client::ExtensionGrants>,
    /// 批准读取失败的原因。
    pub grants_error: Option<String>,
    /// 宿主默认方案的扩展名，按执行顺序；建任务前的授权预检只看这些。
    pub pipeline: Vec<String>,
    /// 读取默认方案失败的原因。
    pub pipeline_error: Option<String>,
    /// 正在执行的扩展动作：扩展名与动作 ID。
    pub running_action: Option<(String, String)>,
    /// 最近一次扩展动作的结果。
    pub action_result: Option<ActionOutcome>,
}

/// 一次扩展动作的结果。
///
/// `transfer-quark` 的「开始授权」会把授权页地址写进结果文本，控制台从中取出
/// 链接自动打开浏览器，也留给用户「在浏览器打开」「复制链接」两个入口。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionOutcome {
    /// 扩展名。
    pub extension: String,
    /// 动作的展示名。
    pub action_label: String,
    /// 宿主返回的结果文本（原样展示）。
    pub text: String,
    /// 结果文本里的第一个链接。
    pub url: Option<String>,
}

/// 从扩展动作的结果文本里取出第一个 `http(s)` 链接，去掉行尾标点。
///
/// `transfer-quark` 的「开始授权」把授权页地址写在多行文本里，控制台据此自动
/// 打开浏览器。
pub fn first_url(text: &str) -> Option<String> {
    for token in text.split_whitespace() {
        if token.starts_with("https://") || token.starts_with("http://") {
            return Some(
                token
                    .trim_end_matches(['。', '，', ',', ')', '）', ']'])
                    .to_owned(),
            );
        }
    }
    None
}

/// 设置页的数据。
#[derive(Default)]
pub struct SettingsView {
    /// 宿主配置：数据库值、环境变量覆盖与默认值。
    pub config: Option<guyu_client::ConfigView>,
    /// 是否正在读取。
    pub loading: bool,
    /// 读取失败的原因。
    pub error: Option<String>,
}

/// 搜索台的数据源搜索状态。
#[derive(Clone, Debug, Default, PartialEq)]
pub enum SearchState {
    /// 没有输入或还没查。
    #[default]
    Idle,
    /// 正在查数据源。
    Loading,
    /// 查到了结果；空列表表示数据源没有匹配。
    Ready(Vec<guyu_api::MediaFound>),
    /// 查询本身失败。
    Failed(String),
}

/// 媒体类型的中文名，用于结果副标题。
pub fn media_kind_label(kind: guyu_api::MediaKind) -> &'static str {
    match kind {
        guyu_api::MediaKind::Series => "剧集",
        guyu_api::MediaKind::Movie => "电影",
    }
}

/// 作品分类的中文名，用于结果副标题。
pub fn category_label(category: guyu_api::Category) -> &'static str {
    match category {
        guyu_api::Category::Animation => "动画",
        guyu_api::Category::Variety => "综艺",
    }
}

/// 数据源结果的副标题：类型 · 分类 · 年份。
fn found_subtitle(found: &guyu_api::MediaFound) -> String {
    let mut text = media_kind_label(found.media.kind).to_owned();
    for category in &found.categories {
        text.push_str(&format!(" · {}", category_label(*category)));
    }
    if let Some(year) = found.year {
        text.push_str(&format!(" · {year}"));
    }
    text
}

/// 快捷选择预设。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    /// 已播但未入库。
    Missing,
    /// 全部已播。
    All,
    /// 最近 20 集。
    Recent,
    /// 清空。
    Clear,
}

/// 计算一次点播要提交的集号。
///
/// 有选集时用选集，没有选集时用整季已播；两者都为空时返回空，调用方不再提交。
pub fn demand_targets(selection: &BTreeSet<u32>, aired: &[u32]) -> Vec<u32> {
    if selection.is_empty() {
        aired.to_vec()
    } else {
        selection.iter().copied().collect()
    }
}

/// 元数据扩展的判别：输入和输出都停留在 `query`。
///
/// 宿主预查只调用 `ExtensionKind::Metadata` 的扩展，它把查询细化成可匹配的元数据；
/// 搜索扩展是 `query → candidates`，不参与预查。按这个形状区分，才不会在预查前
/// 逼用户批准一个这次根本不会被调用的搜索扩展。
fn is_metadata_extension(declaration: &guyu_client::ExtensionDeclaration) -> bool {
    declaration.input == guyu_client::ArtifactKind::Query
        && declaration.output == guyu_client::ArtifactKind::Query
}

/// 域名是否落在批准范围内；与宿主的判定规则保持一致（同域或子域）。
fn host_matches(host: &str, allowed: &str) -> bool {
    host == allowed || host.ends_with(&format!(".{allowed}"))
}

/// 默认方案里会被调用的扩展名，按步骤顺序去重。
pub fn profile_extension_names(profile: &guyu_api::Profile) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for step in &profile.steps {
        let step_names: Vec<&String> = match step {
            guyu_api::ProfileStep::Extension(name) => vec![name],
            guyu_api::ProfileStep::Merge { merge } => merge.iter().collect(),
        };
        for name in step_names {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
    }
    names
}

/// 按宿主的单次上限把集号拆成多批。
///
/// 空输入返回空；`batch` 为 0 时按 1 处理，避免除零。
pub fn split_batches(episodes: &[u32], batch: usize) -> Vec<Vec<u32>> {
    let batch = batch.max(1);
    episodes.chunks(batch).map(<[u32]>::to_vec).collect()
}

/// 把客户端错误转成给用户看的一句话。
///
/// reqwest 的原始错误会带上完整 URL 和内部措辞，直接展示既难读也不该暴露细节；
/// 这里按类别归纳，保留「连不上 / 凭据被拒 / 响应异常」这三种可行动的信息。
pub fn describe_client_error(error: &guyu_client::ClientError) -> String {
    use guyu_client::ClientError;

    match error {
        ClientError::Transport(_) => "无法连接到宿主，请检查地址、网络与端口是否可达".to_owned(),
        ClientError::InvalidUrl => "地址格式不正确".to_owned(),
        ClientError::InvalidApiKey => "API Key 不能为空，且只能包含可见 ASCII 字符".to_owned(),
        ClientError::Http {
            status,
            error: Some(error),
            ..
        } => format!("宿主返回 HTTP {status}：{}", error.message),
        ClientError::Http { status, .. } => format!("宿主返回 HTTP {status}"),
        other => other.to_string(),
    }
}

/// 搜索结果的副标题：原名、年份与类型，空项自动省略。
/// 生成幂等键：宿主只接受 1 到 255 个可见 ASCII 字符。
///
/// 片名等中文内容不能直接拼进键里（客户端会拒绝「幂等键须由 1 到 255 个可见
/// ASCII 字符组成」），这里按 FNV-1a 64 位摘要压成十六进制；同一组输入总是得到
/// 同一个键，重试仍然幂等。
pub fn idempotency_key(prefix: &str, parts: &[&str]) -> String {
    /// FNV-1a 64 位的 offset basis。
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    /// FNV-1a 64 位的素数。
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    let mut hash = OFFSET_BASIS;
    for part in parts {
        for byte in part.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(PRIME);
        }
        // 组分隔，避免 ("ab", "c") 与 ("a", "bc") 得到同一个键。
        hash ^= 0xff;
        hash = hash.wrapping_mul(PRIME);
    }
    format!("{prefix}-{hash:016x}")
}

/// 每次用户发起点播都拿一个新的尝试号。
///
/// 幂等键只保护同一次提交里的多次请求；如果同一集失败后再次点播还复用旧键，
/// 宿主会在 24 小时内重放旧任务，客户端接着启动那个已经结束的任务就会得到 409。
fn next_demand_attempt() -> String {
    static NEXT_ATTEMPT: AtomicU64 = AtomicU64::new(0);
    let sequence = NEXT_ATTEMPT.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    format!("{}-{nanos}-{sequence}", std::process::id())
}

/// 一次点播批次的幂等键。
///
/// 集号必须参与：同一部片同一季再点播别的集是一次新请求，只用媒体、季与批次
/// 序号取键，宿主会把新请求当成旧请求的重放而拒绝（409）。尝试号区分用户每次
/// 发起的点播，同一次提交拆出的多个批次共用它和批次序号。
pub fn demand_idempotency_key(
    media_id: &str,
    season_key: &str,
    episodes: &[u32],
    index: usize,
    total: usize,
    attempt: &str,
) -> String {
    let episodes = super::model::format_episodes(episodes);
    idempotency_key(
        "studio",
        &[
            media_id,
            season_key,
            &episodes,
            &index.to_string(),
            &total.to_string(),
            attempt,
        ],
    )
}

fn media_subtitle(media: &Media) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(original) = media
        .original_title
        .as_ref()
        .filter(|title| !title.is_empty())
    {
        parts.push(original.clone());
    }
    if let Some(year) = media.year {
        parts.push(year.to_string());
    }
    parts.push(media.kind.label().to_owned());
    // 一部剧可能已经入库多季：把所有季号列出来，避免同名条目分不清。
    if !media.seasons.is_empty() {
        let numbers: Vec<String> = media
            .seasons
            .iter()
            .map(|season| season.number.to_string())
            .collect();
        parts.push(format!("第 {} 季", numbers.join("、")));
    }
    parts.join(" · ")
}

/// 解析 `HH:MM` 形式的播出时刻，返回 (时, 分)。
///
/// 只接受 24 小时制两位小时与两位分钟，超出范围返回 `None`。
pub fn parse_clock(text: &str) -> Option<(u32, u32)> {
    let (hour, minute) = text.split_once(':')?;
    let hour: u32 = hour.trim().parse().ok()?;
    let minute: u32 = minute.trim().parse().ok()?;
    (hour < 24 && minute < 60).then_some((hour, minute))
}

/// 解析 `1-5,9` 形式的集号区间。
///
/// # Errors
///
/// 片段不是 `N` 或 `N-M`、集号为 0、超过本季集数、区间反序时返回中文文案。
pub fn parse_episode_range(text: &str, max_episode: u32) -> Result<Vec<u32>, String> {
    let mut episodes = BTreeSet::new();
    for fragment in text.split([',', '，']) {
        let fragment = fragment.trim();
        if fragment.is_empty() {
            return Err("集号不能为空，用逗号分隔".to_owned());
        }

        if let Some((start, end)) = fragment.split_once('-') {
            let start = parse_episode(start.trim(), max_episode)?;
            let end = parse_episode(end.trim(), max_episode)?;
            if start > end {
                return Err(format!("区间 {start}-{end} 起点大于终点"));
            }
            episodes.extend(start..=end);
        } else {
            episodes.insert(parse_episode(fragment, max_episode)?);
        }
    }
    Ok(episodes.into_iter().collect())
}

fn parse_episode(text: &str, max_episode: u32) -> Result<u32, String> {
    let episode: u32 = text
        .parse()
        .map_err(|_| format!("无法识别「{text}」，用 1-5,9 这样的写法"))?;
    if episode == 0 {
        return Err("集号需从 1 开始".to_owned());
    }
    if episode > max_episode {
        return Err(format!("集号不能超过本季的 {max_episode} 集"));
    }
    Ok(episode)
}
