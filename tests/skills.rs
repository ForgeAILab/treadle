use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};

struct Home(PathBuf);
impl Home {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "treadle-skills-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
                + u128::from(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
        ));
        support::create_fixture_dirs(&path).unwrap();
        Self(path)
    }
    fn run(&self, action: &str) -> Output {
        self.run_agents(action, &["--claude"])
    }
    fn run_agents(&self, action: &str, agents: &[&str]) -> Output {
        let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
            .args(["skills", action])
            .args(agents)
            .arg("--dir")
            .arg(&self.0)
            .env("TREADLE_SOCKET", "/tmp/treadle-no-daemon.sock")
            .output()
            .unwrap();
        output
    }
    fn skill(&self, topic: &str) -> PathBuf {
        self.0
            .join(format!(".claude/skills/treadle-{topic}/SKILL.md"))
    }
    fn confirm_codex(&self) {
        let system = self.0.join(".codex/skills/.system");
        support::create_fixture_dirs(system.join("skill-installer/scripts")).unwrap();
        support::create_fixture_dirs(system.join("skill-creator")).unwrap();
        fs::write(
            system.join("skill-installer/SKILL.md"),
            "$CODEX_HOME/skills/<skill-name> defaults to ~/.codex/skills",
        )
        .unwrap();
        fs::write(system.join("skill-installer/scripts/install-skill-from-github.py"), "os.environ.get(\"CODEX_HOME\", os.path.expanduser(\"~/.codex\"))\nos.path.join(_codex_home(), \"skills\")").unwrap();
        fs::write(
            system.join("skill-creator/SKILL.md"),
            "YAML frontmatter requires `name` and `description`",
        )
        .unwrap();
    }
}

#[test]
fn default_install_reports_unconfirmed_agents_and_still_installs_claude() {
    let home = Home::new();
    let output = home.run_agents("install", &[]);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("claude: installed"));
    assert!(text.contains("codex: unsupported"));
    assert!(text.contains("bundled skill-installer documentation is unavailable"));
    assert!(text.contains("smith: unsupported"));
    assert!(!home.0.join(".codex").exists());
}

#[test]
fn confirmed_codex_uses_its_bundled_contract_and_can_be_selected_alone() {
    let home = Home::new();
    home.confirm_codex();
    let system = home.0.join(".codex/skills/.system");
    let output = home.run_agents("install", &["--codex"]);
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("codex: installed"));
    assert!(!home.0.join(".claude").exists());
    for topic in ["setup", "plan", "drive"] {
        assert!(
            home.0
                .join(format!(".codex/skills/treadle-{topic}/SKILL.md"))
                .exists()
        );
    }
    fs::remove_file(system.join("skill-installer/SKILL.md")).unwrap();
    let output = home.run_agents("status", &["--codex", "--json"]);
    let states: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(states[0]["state"], "unsupported");
    assert_eq!(states[0]["owned_skills"], 3);
    assert!(home.run_agents("uninstall", &["--codex"]).status.success());
    assert!(!home.0.join(".codex/skills/treadle-setup").exists());
    assert!(system.join("skill-creator/SKILL.md").exists());
}

#[test]
fn dir_override_ignores_real_codex_home() {
    let home = Home::new();
    let outside = Home::new();
    let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args(["skills", "install", "--dir"])
        .arg(&home.0)
        .env("CODEX_HOME", &outside.0)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(fs::read_dir(&outside.0).unwrap().count(), 0);
}
impl Drop for Home {
    fn drop(&mut self) {
        let _ = support::cleanup_fixture(&self.0);
    }
}

#[test]
fn install_refresh_and_uninstall_preserve_unowned_files() {
    let home = Home::new();
    assert!(home.run("install").status.success());
    for topic in ["setup", "plan", "drive"] {
        let text = fs::read_to_string(home.skill(topic)).unwrap();
        assert!(text.starts_with(&format!("---\nname: treadle-{topic}\ndescription: ")));
        assert!(text.contains("\n---\n"));
        assert!(text.contains("<!-- Managed by Treadle:"));
        assert!(text.contains(&format!(
            "{}' help agent {topic}",
            env!("CARGO_BIN_EXE_treadle")
        )));
        assert!(home.run("install").status.success());
        assert_eq!(fs::read_to_string(home.skill(topic)).unwrap(), text);
    }
    fs::write(home.skill("plan"), "my skill").unwrap();
    let setup = fs::read_to_string(home.skill("setup")).unwrap();
    let output = home.run("install");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unmarked"));
    assert_eq!(fs::read_to_string(home.skill("setup")).unwrap(), setup);
    fs::write(
        home.skill("drive").parent().unwrap().join("notes.txt"),
        "keep",
    )
    .unwrap();
    assert!(home.run("uninstall").status.success());
    assert!(!home.skill("setup").parent().unwrap().exists());
    assert_eq!(fs::read_to_string(home.skill("plan")).unwrap(), "my skill");
    assert!(
        home.skill("drive")
            .parent()
            .unwrap()
            .join("notes.txt")
            .exists()
    );
    assert!(home.run("uninstall").status.success());
}

#[test]
fn unmarked_collision_is_checked_before_writing_any_skill() {
    let home = Home::new();
    support::create_fixture_dirs(home.skill("drive").parent().unwrap()).unwrap();
    fs::write(home.skill("drive"), "mine").unwrap();
    assert!(!home.run("install").status.success());
    assert!(!home.skill("setup").exists());
}

#[cfg(unix)]
#[test]
fn linked_skill_directories_are_not_followed() {
    let home = Home::new();
    let outside = Home::new();
    support::create_fixture_dirs(home.0.join(".claude/skills")).unwrap();
    std::os::unix::fs::symlink(&outside.0, home.skill("setup").parent().unwrap()).unwrap();
    assert!(!home.run("install").status.success());
    assert!(!home.run("uninstall").status.success());
    assert!(!outside.0.join("SKILL.md").exists());
    let output = home.run_agents("status", &["--claude", "--json"]);
    assert!(output.status.success());
    let states: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(states[0]["state"], "blocked");
    assert_eq!(states[0]["owned_skills"], 0);
}

#[cfg(unix)]
#[test]
fn linked_agent_roots_install_and_uninstall_in_the_resolved_directory() {
    for (link, agent, target_skills) in [
        (".claude", "--claude", "skills"),
        (".claude/skills", "--claude", ""),
        (".codex", "--codex", "skills"),
        (".codex/skills", "--codex", ""),
    ] {
        let home = Home::new();
        let target = Home::new();
        let path = home.0.join(link);
        support::create_fixture_dirs(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&target.0, &path).unwrap();
        if agent == "--codex" {
            home.confirm_codex();
        }
        let output = home.run_agents("install", &[agent]);
        assert!(output.status.success(), "{link}: {output:?}");
        for topic in ["setup", "plan", "drive"] {
            assert!(
                target
                    .0
                    .join(target_skills)
                    .join(format!("treadle-{topic}/SKILL.md"))
                    .is_file()
            );
        }
        let output = home.run_agents("status", &[agent, "--json"]);
        let states: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(states[0]["state"], "installed");
        assert!(home.run_agents("uninstall", &[agent]).status.success());
        assert!(fs::symlink_metadata(path).unwrap().file_type().is_symlink());
        assert!(!target.0.join(target_skills).join("treadle-setup").exists());
    }
}

#[test]
fn collisions_and_invalid_roots_report_blocked_without_writing() {
    let home = Home::new();
    support::create_fixture_dirs(home.skill("setup").parent().unwrap()).unwrap();
    fs::write(home.skill("setup"), "not Treadle's skill").unwrap();
    let output = home.run_agents("status", &["--claude", "--json"]);
    assert!(output.status.success());
    let states: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(states[0]["state"], "blocked");
    assert!(!home.skill("plan").exists());

    let home = Home::new();
    fs::write(home.0.join(".claude"), "a file, not a directory").unwrap();
    let output = home.run_agents("status", &["--claude", "--json"]);
    assert!(output.status.success());
    let states: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(states[0]["state"], "blocked");
    assert!(states[0]["reason"].as_str().is_some_and(|s| !s.is_empty()));
}

#[test]
fn default_install_continues_to_codex_after_a_claude_failure() {
    let home = Home::new();
    home.confirm_codex();
    support::create_fixture_dirs(home.skill("setup").parent().unwrap()).unwrap();
    fs::write(home.skill("setup"), "my Claude skill").unwrap();
    let output = home.run_agents("install", &[]);
    assert!(!output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("claude: blocked"));
    assert!(text.contains("codex: installed"));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("claude: refusing to overwrite unmarked")
    );
    for topic in ["setup", "plan", "drive"] {
        assert!(
            home.0
                .join(format!(".codex/skills/treadle-{topic}/SKILL.md"))
                .is_file()
        );
    }
    assert_eq!(
        fs::read_to_string(home.skill("setup")).unwrap(),
        "my Claude skill"
    );
}

#[test]
fn default_install_collects_both_agents_errors_and_returns_json_results() {
    let home = Home::new();
    home.confirm_codex();
    support::create_fixture_dirs(home.skill("setup").parent().unwrap()).unwrap();
    fs::write(home.skill("setup"), "my Claude skill").unwrap();
    let codex = home.0.join(".codex/skills/treadle-setup/SKILL.md");
    support::create_fixture_dirs(codex.parent().unwrap()).unwrap();
    fs::write(codex, "my Codex skill").unwrap();
    let output = home.run_agents("install", &["--json"]);
    assert!(!output.status.success());
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(errors.contains("claude: refusing to overwrite unmarked"));
    assert!(errors.contains("codex: refusing to overwrite unmarked"));
    let states: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(states[0]["state"], "blocked");
    assert_eq!(states[1]["state"], "blocked");
}

#[cfg(unix)]
#[test]
fn linked_skill_files_are_not_followed() {
    let home = Home::new();
    let target = Home::new();
    let file = target.0.join("SKILL.md");
    fs::write(&file, "unowned target").unwrap();
    support::create_fixture_dirs(home.skill("setup").parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&file, home.skill("setup")).unwrap();
    assert!(!home.run("install").status.success());
    assert!(!home.run("uninstall").status.success());
    assert_eq!(fs::read_to_string(file).unwrap(), "unowned target");
}

#[allow(dead_code)]
mod support;
