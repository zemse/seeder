//! The full-screen TUI: terminal lifecycle + async event loop.
//!
//! Architecture (per RESEARCH.md §8): a single `tokio::select!` loop multiplexes
//! crossterm's async `EventStream` (input), a refresh tick (polls the daemon for
//! the torrent list + detail), and the daemon's SSE stats stream (consumed by a
//! background task into an mpsc channel) for snappy top-bar updates. Rendering
//! is separated from IO; daemon-touching work is driven by [`app::Action`]s.

mod app;
mod theme;
mod view;

use std::io::{self, Stdout};
use std::time::Duration;

use anyhow::{Context, Result};
use crossterm::event::{DisableMouseCapture, EnableMouseCapture, Event, EventStream, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use futures_util::StreamExt;
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use tokio::sync::mpsc;

use crate::client::DaemonClient;
use crate::paths::Paths;

use self::app::{Action, App, View};

type Term = Terminal<CrosstermBackend<Stdout>>;

/// Launch the TUI. Auto-starts the daemon if it isn't running.
pub async fn run(paths: &Paths) -> Result<()> {
    let client = DaemonClient::ensure_running(paths).await?;

    let mut terminal = setup_terminal().context("initializing terminal")?;
    // Run the loop, then always restore the terminal even on error.
    let result = event_loop(&mut terminal, &client, paths).await;
    restore_terminal(&mut terminal).ok();
    result
}

async fn event_loop(terminal: &mut Term, client: &DaemonClient, paths: &Paths) -> Result<()> {
    let mut app = App::new();
    refresh(&mut app, client).await;

    // Background task: stream SSE global stats into the loop.
    let (tx, mut stats_rx) = mpsc::unbounded_channel();
    let sse_paths = paths.clone();
    let sse_task = tokio::spawn(async move {
        let c = DaemonClient::new(&sse_paths);
        if let Ok(stream) = c.events().await {
            let mut stream = std::pin::pin!(stream);
            while let Some(Ok(gs)) = stream.next().await {
                if tx.send(gs).is_err() {
                    break;
                }
            }
        }
    });

    // Explore browse/search results flow back in over this channel, tagged with
    // the request epoch so a stale response can be dropped. The fetch runs on a
    // spawned task so it never blocks the UI.
    let (explore_tx, mut explore_rx) =
        mpsc::unbounded_channel::<(u64, u32, crate::search::Outcome)>();

    let mut input = EventStream::new();
    let mut ticker = tokio::time::interval(Duration::from_millis(1000));

    loop {
        terminal.draw(|f| view::render(f, &mut app))?;
        if app.should_quit {
            break;
        }

        tokio::select! {
            maybe_event = input.next() => {
                match maybe_event {
                    Some(Ok(event)) => {
                        let action = handle_event(&mut app, event);
                        exec_action(&mut app, client, &explore_tx, action).await;
                    }
                    Some(Err(_)) | None => break,
                }
            }
            _ = ticker.tick() => {
                refresh(&mut app, client).await;
            }
            Some(gs) = stats_rx.recv() => {
                app.global = gs;
            }
            Some((epoch, page, outcome)) = explore_rx.recv() => {
                app.set_explore_results(epoch, page, outcome);
            }
        }
    }

    sse_task.abort();
    Ok(())
}

/// Translate a crossterm event into an [`Action`] via the app reducer.
fn handle_event(app: &mut App, event: Event) -> Action {
    match event {
        // Only react to key *press* (Windows sends release events too).
        Event::Key(key) if key.kind == KeyEventKind::Press => app.on_key(key),
        Event::Mouse(m) => app.on_mouse(m),
        _ => Action::None,
    }
}

/// Perform a daemon-touching action and reflect the result in the UI.
async fn exec_action(
    app: &mut App,
    client: &DaemonClient,
    explore_tx: &mpsc::UnboundedSender<(u64, u32, crate::search::Outcome)>,
    action: Action,
) {
    let outcome: Result<Option<String>> = match action {
        Action::None => return,
        Action::Quit => {
            app.should_quit = true;
            return;
        }
        // Kick off a browse of one avenue's feed on a background task; results
        // arrive over `explore_rx`, tagged with `epoch` so a stale response is
        // dropped.
        Action::Browse {
            epoch,
            source,
            feed,
            page,
        } => {
            let tx = explore_tx.clone();
            tokio::spawn(async move {
                let _ = tx.send((epoch, page, crate::search::browse(source, feed, page).await));
            });
            return;
        }
        // Search one avenue on a background task.
        Action::ExploreSearch {
            epoch,
            source,
            query,
            page,
        } => {
            let tx = explore_tx.clone();
            tokio::spawn(async move {
                let _ = tx.send((epoch, page, crate::search::search_one(source, &query, page).await));
            });
            return;
        }
        // Resolve the chosen result's magnet (fetching the 1337x detail page if
        // needed) and add it to the daemon.
        Action::AddHit(i) => {
            let Some(hit) = app.explore.hits.get(i).cloned() else {
                return;
            };
            app.set_status(format!("resolving “{}” …", hit.name));
            match crate::search::resolve_magnet(&hit.magnet).await {
                Ok(magnet) => match client
                    .add(&crate::protocol::AddRequest {
                        source: magnet,
                        paused: false,
                        output_dir: None,
                        only_files_regex: None,
                        peers: Vec::new(),
                    })
                    .await
                {
                    Ok(_) => {
                        app.explore.added.insert(i);
                        app.set_status(format!("added: {}", hit.name));
                    }
                    Err(e) => app.set_status(format!("add failed: {e:#}")),
                },
                Err(e) => app.set_status(format!("couldn't get magnet: {e:#}")),
            }
            refresh(app, client).await;
            return;
        }
        // Local OS actions (the daemon shares this host): no daemon round-trip
        // and no refresh needed.
        Action::OpenPath(path) => {
            match crate::open::open(&path) {
                Ok(()) => app.set_status(format!("opening {path}")),
                Err(e) => app.set_status(format!("open failed: {e}")),
            }
            return;
        }
        Action::RevealPath(path) => {
            match crate::open::reveal(&path) {
                Ok(()) => app.set_status("revealing in file manager"),
                Err(e) => app.set_status(format!("reveal failed: {e}")),
            }
            return;
        }
        Action::Pause(id) => client
            .pause(&id)
            .await
            .map(|_| Some(format!("paused {id}"))),
        Action::Resume(id) => client
            .resume(&id)
            .await
            .map(|_| Some(format!("resumed {id}"))),
        Action::Remove { id, with_data } => client
            .remove(&id, with_data)
            .await
            .map(|_| Some(format!("removed {id}"))),
        Action::Add(src) => match client
            .add(&crate::protocol::AddRequest {
                source: src,
                paused: false,
                output_dir: None,
                only_files_regex: None,
                peers: Vec::new(),
            })
            .await
        {
            Ok(r) => Ok(Some(format!("added {}", r.info_hash))),
            Err(e) => Err(e),
        },
        Action::OpenDetail(id) => match client.info(&id).await {
            Ok(info) => {
                app.detail = Some(info);
                app.view = View::Detail;
                app.detail_tab = app::DetailTab::Overview;
                app.detail_file = 0;
                Ok(None)
            }
            Err(e) => Err(e),
        },
        Action::CopyMagnet(id) => match client.magnet(&id).await {
            Ok(m) => Ok(Some(m)),
            Err(e) => Err(e),
        },
    };

    match outcome {
        Ok(Some(msg)) => app.set_status(msg),
        Ok(None) => {}
        Err(e) => app.set_status(format!("error: {e:#}")),
    }

    // Reflect the change immediately rather than waiting for the next tick.
    refresh(app, client).await;
}

/// Poll the daemon for fresh data (torrent list, global stats, open detail).
async fn refresh(app: &mut App, client: &DaemonClient) {
    if let Ok(list) = client.list_torrents().await {
        app.set_torrents(list.torrents);
    }
    if let Ok(stats) = client.stats().await {
        app.global = stats;
    }
    if let Ok(health) = client.health().await {
        app.nat = Some(health.nat);
    }
    // Keep the open detail view live.
    if app.view == View::Detail {
        if let Some(id) = app.detail.as_ref().map(|d| d.summary.id.to_string()) {
            if let Ok(info) = client.info(&id).await {
                app.detail = Some(info);
            }
        }
    }
}

fn setup_terminal() -> Result<Term> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    // Restore the terminal if a panic unwinds through the UI.
    install_panic_hook();
    let backend = CrosstermBackend::new(stdout);
    Ok(Terminal::new(backend)?)
}

fn restore_terminal(terminal: &mut Term) -> Result<()> {
    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;
    Ok(())
}

/// Best-effort terminal restore on panic, so a crash doesn't leave the user's
/// terminal in raw/alt-screen mode.
fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen, DisableMouseCapture);
        prev(info);
    }));
}
