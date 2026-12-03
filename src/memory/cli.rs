use super::model::{Change, Index, Note, Search, Write};
use crate::{
    client::{self, Client},
    model::AgentEvent,
};
use anyhow::Result;
use clap::Subcommand;

#[derive(Subcommand)]
pub enum Command {
    Promote {
        id: String,
        #[arg(long)]
        to: String,
    },
    Search {
        #[arg(default_value = "")]
        query: String,
        #[arg(long)]
        area: Option<String>,
        #[arg(long)]
        kind: Option<String>,
        #[arg(long, default_value = "all", value_parser = ["project", "user", "all"])]
        scope: String,
    },
    Show {
        id: String,
    },
    Add {
        #[arg(long)]
        kind: String,
        #[arg(long, default_value = "general")]
        area: String,
        #[arg(long)]
        title: String,
        #[arg(long)]
        body: Option<String>,
        #[arg(long)]
        user: bool,
    },
    Edit {
        id: String,
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        area: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        body: Option<String>,
        #[arg(long)]
        expected_updated: Option<u64>,
    },
    Retire {
        id: String,
        #[arg(long)]
        expected_updated: Option<u64>,
    },
}

fn body(value: String) -> Result<String> {
    if value != "-" {
        return Ok(value);
    }
    let mut text = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)?;
    Ok(text)
}

pub async fn run(command: Command) -> Result<()> {
    if let Command::Search {
        query,
        area,
        kind,
        scope,
    } = command
    {
        let search = Search {
            query,
            area,
            kind,
            scope,
        };
        for note in search_notes(&search).await? {
            println!(
                "{} · {} · {} · {}\n{}\n{}\n",
                note.id, note.scope, note.kind, note.area, note.title, note.body
            );
        }
        return Ok(());
    }
    if let Command::Show { id } = command {
        let index = offline_index()?;
        let note = index
            .notes
            .iter()
            .find(|note| note.id == id)
            .ok_or_else(|| anyhow::anyhow!("unknown memory id"))?;
        print!("{}", note.markdown());
        return Ok(());
    }
    let change = match command {
        Command::Promote { id, to } => Change::Promote { id, to },
        Command::Search { .. } | Command::Show { .. } => unreachable!(),
        Command::Add {
            kind,
            area,
            title,
            body: text,
            user,
        } => Change::Add {
            kind,
            area,
            title,
            body: body(text.unwrap_or_default())?,
            user,
        },
        Command::Edit {
            id,
            kind,
            area,
            title,
            body: text,
            expected_updated,
        } => Change::Edit {
            id,
            kind,
            area,
            title,
            body: text.map(body).transpose()?,
            expected_updated,
        },
        Command::Retire {
            id,
            expected_updated,
        } => Change::Retire {
            id,
            expected_updated,
        },
    };
    let write = Write {
        request: crate::sessions::uuid()?,
        change,
    };
    if let Some(dot) = client::task_dir(&std::env::current_dir()?) {
        let task = std::env::var("TREADLE_TASK").ok();
        if let Some(file) = client::events_file(&dot, task.as_deref()) {
            client::append_event(
                &dot,
                &file,
                &AgentEvent::Memory {
                    write: write.clone(),
                },
            )?;
            let id = match &write.change {
                Change::Add { user, .. } => {
                    format!("{}{}", if *user { "u" } else { "m" }, write.request)
                }
                Change::Edit { id, .. }
                | Change::Retire { id, .. }
                | Change::Promote { id, .. } => id.clone(),
            };
            println!("memory queued: {id}");
            return Ok(());
        }
    }
    let note: Note = Client::discover()?
        .post("/api/memory", serde_json::to_value(write)?)
        .await?;
    println!("{}: {}", note.id, note.title);
    Ok(())
}

async fn search_notes(search: &Search) -> Result<Vec<Note>> {
    let mut url = reqwest::Url::parse("http://localhost/api/memory")?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs
            .append_pair("query", &search.query)
            .append_pair("scope", &search.scope);
        if let Some(area) = &search.area {
            pairs.append_pair("area", area);
        }
        if let Some(kind) = &search.kind {
            pairs.append_pair("kind", kind);
        }
    }
    if let Ok(client) = Client::discover() {
        match tokio::time::timeout(
            std::time::Duration::from_secs(2),
            client.get::<Vec<Note>>(&format!(
                "{}?{}",
                url.path(),
                url.query().unwrap_or_default()
            )),
        )
        .await
        {
            Ok(Ok(notes)) => return Ok(notes),
            Ok(Err(error)) if error.downcast_ref::<client::HttpError>().is_some() => {
                return Err(error);
            }
            _ => {}
        }
    }
    Ok(offline_index()?.search(search))
}

fn offline_index() -> Result<Index> {
    let cwd = std::env::current_dir()?;
    let dot = client::task_dir(&cwd)
        .or_else(|| {
            cwd.ancestors()
                .map(|path| path.join(".treadle"))
                .find(|path| path.join("memory/index.json").is_file())
        })
        .ok_or_else(|| anyhow::anyhow!("no memory mirror; connect to the project daemon first"))?;
    Ok(serde_json::from_slice(&std::fs::read(
        dot.join("memory/index.json"),
    )?)?)
}
