//! A real `AppHandle` and a real database, for tests that drive real code.
//!
//! The agent loop takes an `AppHandle` because it emits progress and reads
//! managed state, and for a long time that was reason enough not to test it:
//! every test stopped at a helper function, and the loop itself — the part
//! that decides when a turn ends, what a ceiling does to a draft, whether a
//! malformed call gets a second chance — was only ever exercised by running
//! the app by hand. Tauri's mock runtime removes the excuse.
//!
//! Test-only: `test_support` is `#[cfg(test)]` in `lib.rs`, so nothing here
//! exists in a shipped build.

use std::path::{Path, PathBuf};

use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};
use tauri::{AppHandle, Manager};

/// The handle the tests pass wherever the app passes a real one. The agent
/// path is generic over the Tauri runtime precisely so this can stand in.
pub type TestApp = AppHandle<MockRuntime>;

use crate::agent::AgentConfig;
use crate::model::ChatRequest;
use crate::store::projects::Stage;
use crate::store::Db;

/// A throwaway directory that removes itself.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "devloop-test-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch directory");
        Scratch(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn write(&self, relative: &str, body: &str) -> PathBuf {
        let target = self.0.join(relative);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).expect("scratch parent");
        }
        std::fs::write(&target, body).expect("scratch write");
        target
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An app on the mock runtime, with nothing managed.
pub fn app() -> TestApp {
    mock_builder()
        .build(mock_context(noop_assets()))
        .expect("mock app")
        .handle()
        .clone()
}

/// An app managing a fresh database and an empty price table — the state the
/// agent loop reads. The database file lives in `scratch`, so it goes away
/// with it.
pub fn app_with_db(scratch: &Scratch) -> TestApp {
    app_with_window(scratch, None)
}

/// The same, with a stated context window for `test-model`, so a test can put
/// the loop up against a ceiling it would otherwise never reach. `None` leaves
/// the model unpriced and unmeasured, which is the ordinary case for a custom
/// endpoint.
pub fn app_with_window(scratch: &Scratch, window: Option<i64>) -> TestApp {
    let handle = app();
    let db = Db::open(&scratch.path().join("test.db")).expect("database");
    handle.manage(db);
    let prices = match window {
        Some(window) => {
            let mut models = std::collections::HashMap::new();
            models.insert(
                "test-model".to_owned(),
                crate::cost::Price {
                    input_per_token: 0.0,
                    cached_input_per_token: None,
                    output_per_token: 0.0,
                    max_input_tokens: Some(window),
                },
            );
            crate::cost::PriceTable::with_models(models)
        }
        None => crate::cost::PriceTable::default(),
    };
    handle.manage(prices);
    handle
}

/// The rows the agent loop's foreign keys need before it can audit anything:
/// a project, a conversation, and the assistant message the turn writes into.
pub struct Seeded {
    pub project_id: i64,
    pub conversation_id: i64,
    pub message_id: i64,
}

pub fn seed(handle: &TestApp, root: &Path) -> Seeded {
    let db = handle.state::<Db>();
    let project = db
        .with_mut(|conn| {
            crate::store::projects::insert(
                conn,
                &crate::store::projects::NewProject {
                    name: "fixture",
                    root_path: &root.display().to_string(),
                    is_git: false,
                },
                |_| 60,
                crate::store::projects::Shell::Sh,
            )
        })
        .expect("project");
    let conversation = db
        .with(|conn| crate::store::conversations::create(conn, project.id, "turn"))
        .expect("conversation");
    let message = db
        .with(|conn| {
            crate::store::messages::create(
                conn,
                conversation.id,
                crate::store::messages::Role::Assistant,
                "",
            )
        })
        .expect("message");
    Seeded {
        project_id: project.id,
        conversation_id: conversation.id,
        message_id: message.id,
    }
}

/// A sink that keeps what it was given, so a test can assert on the durable
/// text a turn produced.
#[derive(Default)]
pub struct TextSink {
    pub text: String,
    pub statuses: Vec<String>,
}

impl crate::model::Sink for TextSink {
    fn on_delta(&mut self, text: &str) {
        self.text.push_str(text);
    }

    fn on_status(&mut self, status: &str) {
        self.statuses.push(status.to_owned());
    }
}

/// Make `path` a Git repository with one commit, so the parts of the app that
/// require one — the draft rehearsal, checkpoints — are reachable.
pub fn git_init(path: &Path) {
    let repo = git2::Repository::init(path).expect("git init");
    let mut config = repo.config().expect("git config");
    config.set_str("user.name", "Test").expect("user.name");
    config
        .set_str("user.email", "test@local")
        .expect("user.email");
    let mut index = repo.index().expect("index");
    index
        .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
        .expect("add");
    index.write().expect("write index");
    let tree = repo
        .find_tree(index.write_tree().expect("write tree"))
        .expect("tree");
    let signature = repo.signature().expect("signature");
    repo.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("commit");
}

/// Save a stage command on the fixture project, the way the setup screen does.
pub fn set_command(handle: &TestApp, project_id: i64, stage: Stage, command: &str) {
    let db = handle.state::<Db>();
    let existing = db
        .with(|conn| crate::store::projects::commands_for(conn, project_id))
        .expect("commands");
    let updated = existing
        .into_iter()
        .map(|mut candidate| {
            if candidate.stage == stage {
                candidate.command = Some(command.to_owned());
                candidate.enabled = true;
                candidate.shell = crate::store::projects::Shell::Sh;
            }
            candidate
        })
        .collect::<Vec<_>>();
    db.with_mut(|conn| crate::store::projects::upsert_commands(conn, project_id, &updated))
        .expect("upsert commands");
}

/// A request shaped the way `ipc::chat` shapes one, for a fixture project.
///
/// The agent config is the caller's, because every interesting loop test is a
/// statement about a ceiling: one round, two local calls, no tool tokens left.
pub fn request(project: &crate::store::projects::Project, agent: AgentConfig) -> ChatRequest {
    let settings = crate::store::settings::Settings::default();
    let registry = crate::agent::tools::ToolRegistry::from_parts(
        crate::agent::tools::Availability {
            probe: false,
            git: false,
            diagnostics: false,
        },
        agent.enabled,
        agent.web_search_enabled,
        true,
        true,
    );
    let runtime = crate::model::prompt::runtime_contract(
        project,
        &settings,
        &agent,
        &registry,
        crate::model::prompt::PromptMode::Interactive,
        None,
    );
    let bundle = crate::model::prompt::build_bundle(&project.instructions, None, &[], runtime);
    ChatRequest {
        provider: "openai".to_owned(),
        provider_transport: "responses".to_owned(),
        web_search_requested: false,
        base_url: "http://localhost/v1".to_owned(),
        model: "test-model".to_owned(),
        utility_model: "test-model".to_owned(),
        prompt_bundle: bundle.clone(),
        reformat_prompt_bundle: bundle,
        history: Vec::new(),
        user_message: "add a page".to_owned(),
        user_images: Vec::new(),
        tools: vec![crate::model::prompt::changeset_tool()],
        tool_choice: crate::model::ToolChoice::Auto,
        agent,
        agent_tools: registry,
    }
}

/// The guard defaults, with the ceilings a test wants to move left alone.
pub fn agent_config() -> AgentConfig {
    let guards = crate::store::settings::Settings::default().guards;
    AgentConfig {
        enabled: true,
        web_search_enabled: false,
        max_rounds: guards.max_agent_rounds,
        max_local_tool_calls: guards.max_local_tool_calls,
        max_web_search_calls: 0,
        max_tool_tokens: guards.max_agent_tool_tokens,
        max_files_per_call: guards.max_files_per_tool_call,
        max_search_results: guards.max_search_results,
        timeout_seconds: guards.discovery_timeout_seconds,
        max_excerpt_chars: guards.max_excerpt_chars,
        max_verify_calls: crate::constants::MAX_VERIFY_CALLS,
        verify_timeout_seconds: crate::constants::VERIFY_TIMEOUT_SECONDS,
    }
}
