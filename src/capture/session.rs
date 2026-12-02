//! Opening a screen-cast session: who we ask for pixels.
//!
//! Two providers, tried in order:
//!
//! 1. **Mutter's own screen-cast API** (`org.gnome.Mutter.ScreenCast`), the
//!    one GNOME Shell's built-in recorder uses. It needs no permission
//!    dialog, starts in a few milliseconds, and — the part that matters for
//!    performance — `RecordArea` makes the compositor produce *only the
//!    selected region*. A 1000x600 region on a 4K display then costs the
//!    desktop about 7% of what a full-monitor stream would, instead of a
//!    4K readback every frame that we then mostly throw away.
//! 2. **The XDG desktop portal**, everywhere else. It streams whole
//!    monitors, so a region is cropped on our side, and it shows a consent
//!    dialog the first time (a restore token makes later runs silent).
//!
//! Either way the result is a PipeWire node, consumed by [`super::stream`].

use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::sync::mpsc;
use std::time::Duration;

use zbus::zvariant::{OwnedObjectPath, Value};

use super::stream::Crop;

/// What to capture, in the compositor's logical coordinate space.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// A whole output.
    Screen {
        connector: String,
        position: (i32, i32),
        size: (i32, i32),
    },
    /// A rectangle in logical pixels; `output_*` describe the output it
    /// lies on. `stage` is the same rectangle as `[x, y, w, h]` in the
    /// units Mutter's own API counts in (see [`mutter_stage`]).
    Region {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        stage: [i32; 4],
        output_position: (i32, i32),
        output_size: (i32, i32),
    },
}

pub struct SessionRequest {
    pub target: Target,
    pub show_cursor: bool,
    /// Portal restore token from an earlier run, if any.
    pub restore_token: Option<String>,
}

pub struct Session {
    pub node_id: u32,
    pub remote: Option<OwnedFd>,
    /// Sub-rectangle of the stream to keep (portal region captures).
    pub crop: Option<Crop>,
    /// A new portal restore token to remember.
    pub restore_token: Option<String>,
    pub provider: &'static str,
    /// Dropping this closes the session.
    _guard: Guard,
}

enum Guard {
    Mutter {
        connection: zbus::blocking::Connection,
        session: OwnedObjectPath,
    },
    Portal {
        _stop: mpsc::Sender<()>,
    },
}

impl Drop for Guard {
    fn drop(&mut self) {
        if let Guard::Mutter {
            connection,
            session,
        } = self
        {
            let _ = connection.call_method(
                Some(MUTTER),
                session.as_str(),
                Some("org.gnome.Mutter.ScreenCast.Session"),
                "Stop",
                &(),
            );
        }
        // The portal thread closes its session when `_stop` is dropped.
    }
}

const MUTTER: &str = "org.gnome.Mutter.ScreenCast";
const SETUP_TIMEOUT: Duration = Duration::from_secs(5);

/// Open a session with the best available provider.
pub fn open(request: SessionRequest) -> Result<Session, String> {
    if std::env::var_os("HEARTKELP_FORCE_PORTAL").is_none() {
        match open_mutter(&request) {
            Ok(session) => return Ok(session),
            Err(e) => {
                eprintln!("heartkelp: compositor capture unavailable ({e}); using the portal")
            }
        }
    }
    open_portal(request)
}

/// Open a session with the compositor's own API only: never shows a dialog.
pub fn open_mutter(request: &SessionRequest) -> Result<Session, String> {
    let err = |e: zbus::Error| e.to_string();
    let connection = zbus::blocking::Connection::session().map_err(err)?;
    let root =
        zbus::blocking::Proxy::new(&connection, MUTTER, "/org/gnome/Mutter/ScreenCast", MUTTER)
            .map_err(err)?;
    let no_options: HashMap<&str, Value> = HashMap::new();
    let session_path: OwnedObjectPath = root.call("CreateSession", &(no_options,)).map_err(err)?;
    // From here on the guard stops the session if anything fails.
    let guard = Guard::Mutter {
        connection: connection.clone(),
        session: session_path.clone(),
    };

    let session = zbus::blocking::Proxy::new(
        &connection,
        MUTTER,
        session_path.as_str(),
        "org.gnome.Mutter.ScreenCast.Session",
    )
    .map_err(err)?;

    // cursor-mode: 0 hidden, 1 embedded in the frames, 2 sent as metadata.
    let mut options: HashMap<&str, Value> = HashMap::new();
    options.insert(
        "cursor-mode",
        Value::U32(if request.show_cursor { 1 } else { 0 }),
    );
    let stream_path: OwnedObjectPath = match &request.target {
        Target::Screen { connector, .. } => session
            .call("RecordMonitor", &(connector.as_str(), options))
            .map_err(err)?,
        Target::Region {
            stage: [x, y, w, h],
            ..
        } => session
            .call("RecordArea", &(*x, *y, *w, *h, options))
            .map_err(err)?,
    };

    let stream = zbus::blocking::Proxy::new(
        &connection,
        MUTTER,
        stream_path.as_str(),
        "org.gnome.Mutter.ScreenCast.Stream",
    )
    .map_err(err)?;
    // Subscribe before starting, or the signal can be missed.
    let mut added = stream.receive_signal("PipeWireStreamAdded").map_err(err)?;
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("mutter-stream-added".into())
        .spawn(move || {
            if let Some(message) = added.next() {
                let _ = tx.send(message.body().deserialize::<u32>().ok());
            }
        })
        .map_err(|e| e.to_string())?;
    session.call::<_, _, ()>("Start", &()).map_err(err)?;

    let node_id = rx
        .recv_timeout(SETUP_TIMEOUT)
        .map_err(|_| "timed out waiting for the compositor's stream".to_string())?
        .ok_or("the compositor sent an unreadable stream id")?;

    Ok(Session {
        node_id,
        remote: None,
        crop: None,
        restore_token: None,
        provider: "mutter",
        _guard: guard,
    })
}

fn open_portal(request: SessionRequest) -> Result<Session, String> {
    struct Opened {
        node_id: u32,
        remote: OwnedFd,
        position: Option<(i32, i32)>,
        size: Option<(i32, i32)>,
        restore_token: Option<String>,
    }

    let (result_tx, result_rx) = mpsc::channel::<Result<Opened, String>>();
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let show_cursor = request.show_cursor;
    let token = request.restore_token.clone();

    // The portal session borrows its proxy, so it lives on this thread for
    // as long as the recording does and is closed here when asked to stop.
    std::thread::Builder::new()
        .name("portal-session".into())
        .spawn(move || {
            pollster::block_on(async move {
                use ashpd::desktop::PersistMode;
                use ashpd::desktop::screencast::{CursorMode, Screencast, SourceType};

                let setup = async {
                    let proxy = Screencast::new().await?;
                    let session = proxy.create_session().await?;
                    proxy
                        .select_sources(
                            &session,
                            if show_cursor {
                                CursorMode::Embedded
                            } else {
                                CursorMode::Hidden
                            },
                            SourceType::Monitor.into(),
                            false,
                            token.as_deref(),
                            PersistMode::ExplicitlyRevoked,
                        )
                        .await?
                        .response()?;
                    let response = proxy.start(&session, None).await?.response()?;
                    let stream = response
                        .streams()
                        .first()
                        .ok_or(ashpd::Error::NoResponse)?
                        .clone();
                    let remote = proxy.open_pipe_wire_remote(&session).await?;
                    let opened = Opened {
                        node_id: stream.pipe_wire_node_id(),
                        remote,
                        position: stream.position(),
                        size: stream.size(),
                        restore_token: response.restore_token().map(str::to_owned),
                    };
                    Ok::<_, ashpd::Error>((proxy, session, opened))
                };
                match setup.await {
                    Ok((_proxy, session, opened)) => {
                        let _ = result_tx.send(Ok(opened));
                        // Blocks this dedicated thread until the recorder
                        // lets go of the session.
                        let _ = stop_rx.recv();
                        let _ = session.close().await;
                    }
                    Err(e) => {
                        let _ = result_tx.send(Err(portal_error(e)));
                    }
                }
            });
        })
        .map_err(|e| e.to_string())?;

    // No timeout: the user may be reading the consent dialog.
    let opened = result_rx
        .recv()
        .map_err(|_| "the portal session ended unexpectedly".to_string())??;

    let crop = match &request.target {
        Target::Screen { .. } => None,
        Target::Region {
            x,
            y,
            width,
            height,
            output_position,
            output_size,
            ..
        } => {
            // The portal reports where the chosen monitor sits; fall back
            // to the output the region was drawn on.
            let (ox, oy) = opened.position.unwrap_or(*output_position);
            let (ow, oh) = opened.size.unwrap_or(*output_size);
            if ow <= 0 || oh <= 0 {
                return Err("the portal did not describe the shared monitor".into());
            }
            let fx = (*x - ox) as f64 / ow as f64;
            let fy = (*y - oy) as f64 / oh as f64;
            let fw = *width as f64 / ow as f64;
            let fh = *height as f64 / oh as f64;
            if fx < 0.0 || fy < 0.0 || fx + fw > 1.0 + 1e-6 || fy + fh > 1.0 + 1e-6 {
                return Err("the selected region is not on the monitor that was shared".into());
            }
            Some(Crop {
                x: fx,
                y: fy,
                w: fw.min(1.0 - fx),
                h: fh.min(1.0 - fy),
            })
        }
    };

    Ok(Session {
        node_id: opened.node_id,
        remote: Some(opened.remote),
        crop,
        restore_token: opened.restore_token,
        provider: "portal",
        _guard: Guard::Portal { _stop: stop_tx },
    })
}

fn portal_error(e: ashpd::Error) -> String {
    match e {
        ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled) => {
            "Screen sharing was cancelled".into()
        }
        other => format!("Screen sharing failed: {other}"),
    }
}

/// How Mutter's stage relates to an output's logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageLayout {
    /// Stage units per logical pixel.
    pub scale: f64,
    /// Stage position of the output's top-left corner, when known.
    pub origin: Option<(i32, i32)>,
}

impl StageLayout {
    /// What to assume when Mutter cannot be asked (any other compositor).
    pub const LOGICAL: StageLayout = StageLayout {
        scale: 1.0,
        origin: None,
    };
}

/// Ask Mutter how its stage is laid out around the output `connector`.
///
/// Mutter arranges the desktop in one of two ways. In *logical* mode
/// (fractional scaling enabled) its stage counts logical pixels, like
/// Wayland clients do. In *physical* mode — still the default with plain
/// 2x scaling — the stage counts device pixels, so a rectangle handed to
/// `RecordArea` must be multiplied by the output's scale, or a smaller area
/// in the wrong place is captured.
pub fn mutter_stage(connector: &str) -> StageLayout {
    type Props = HashMap<String, zbus::zvariant::OwnedValue>;
    type Id = (String, String, String, String);
    type Mode = (String, i32, i32, f64, f64, Vec<f64>, Props);
    type Monitor = (Id, Vec<Mode>, Props);
    type Logical = (i32, i32, f64, u32, bool, Vec<Id>, Props);
    const DISPLAY_CONFIG: &str = "org.gnome.Mutter.DisplayConfig";

    let query = || -> Option<StageLayout> {
        let connection = zbus::blocking::Connection::session().ok()?;
        let reply = connection
            .call_method(
                Some(DISPLAY_CONFIG),
                "/org/gnome/Mutter/DisplayConfig",
                Some(DISPLAY_CONFIG),
                "GetCurrentState",
                &(),
            )
            .ok()?;
        let body = reply.body();
        let (_serial, _monitors, logical, properties): (u32, Vec<Monitor>, Vec<Logical>, Props) =
            body.deserialize().ok()?;
        // 1 = logical, 2 = physical. Mutter too old to say only knows the
        // physical layout.
        let physical = properties
            .get("layout-mode")
            .and_then(|v| u32::try_from(v).ok())
            .is_none_or(|mode| mode == 2);
        let (x, y, scale, ..) = logical
            .iter()
            .find(|l| l.5.iter().any(|id| id.0 == connector))?;
        Some(StageLayout {
            scale: if physical { scale.max(1.0) } else { 1.0 },
            origin: Some((*x, *y)),
        })
    };
    query().unwrap_or(StageLayout::LOGICAL)
}
