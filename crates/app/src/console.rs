//! Line-based user steering. Only the host can address arbitrary agents.
use anyhow::{Context, Result, bail, ensure};
use x_agent::{AgentInfo, Control, Handle, Id};

enum Input {
    Control(Control),
    Inspect(Option<Id>),
}

fn target(s: &str) -> Result<Id> {
    let id = s.parse::<Id>().context("expected a positive agent id")?;
    ensure!(id > 0, "agent id must be positive");
    Ok(id)
}
fn parse(line: String) -> Result<Input> {
    if !line.starts_with('/') {
        return Ok(Input::Control(Control::User(1, line)));
    }
    let (command, rest) = line.split_once(char::is_whitespace).unwrap_or((&line, ""));
    let rest = rest.trim();
    let id = || if rest.is_empty() { Ok(1) } else { target(rest) };
    Ok(match command {
        "/agents" if rest.is_empty() => Input::Inspect(None),
        "/inspect" => Input::Inspect(Some(target(rest)?)),
        "/cancel" => Input::Control(Control::Cancel(id()?)),
        "/pause" => Input::Control(Control::Pause(id()?)),
        "/resume" => Input::Control(Control::Resume(id()?)),
        "/send" => {
            let (to, text) = rest
                .split_once(char::is_whitespace)
                .context("usage: /send ID MESSAGE")?;
            let text = text.trim_start();
            ensure!(!text.is_empty(), "cannot send empty message");
            Input::Control(Control::User(target(to)?, text.into()))
        }
        _ => bail!(
            "commands: /agents, /inspect ID, /send ID MESSAGE, /pause [ID], /resume [ID], /cancel [ID]"
        ),
    })
}

async fn dispatch(handle: &Handle, line: String) -> Result<()> {
    match parse(line)? {
        Input::Control(action) => handle.send(action).await,
        Input::Inspect(target) => {
            let updates = handle.subscribe();
            let snapshot = updates.borrow();
            let rows: Vec<_> = snapshot
                .agents
                .values()
                .filter(|a| target.is_none_or(|id| a.id == id))
                .map(AgentInfo::from)
                .collect();
            ensure!(!rows.is_empty(), "unknown agent");
            eprintln!("{}", serde_json::to_string(&rows)?);
            Ok(())
        }
    }
}

pub(crate) fn start(handle: Handle) {
    // Tokio stdin uses a blocking thread that would hold shutdown open.
    let executor = tokio::runtime::Handle::current();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if let Err(e) = executor.block_on(dispatch(&handle, line)) {
                eprintln!("{e}");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn commands_require_explicit_valid_ids() {
        assert!(matches!(
            parse("/cancel".into()),
            Ok(Input::Control(Control::Cancel(1)))
        ));
        assert!(matches!(
            parse("/pause 2".into()),
            Ok(Input::Control(Control::Pause(2)))
        ));
        assert!(matches!(
            parse("/resume 3".into()),
            Ok(Input::Control(Control::Resume(3)))
        ));
        assert!(
            matches!(parse("/send 42   /cancel".into()),Ok(Input::Control(Control::User(42,s))) if s=="/cancel")
        );
        for invalid in [
            "/send",
            "/send -1 hello",
            "/pause 0",
            "/inspect",
            "/cancel 1 x",
            "/agents 2",
        ] {
            assert!(parse(invalid.into()).is_err(), "{invalid}");
        }
    }
}
