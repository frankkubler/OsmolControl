//! Keys for the trainer app, for controller buttons that drive its keyboard shortcuts (steering,
//! MyWhoosh's interface and emotes).
//!
//! The keys come from a virtual keyboard made with uinput, which the desktop treats like a real
//! one. X11's XTEST is not used: GNOME on Wayland turns it into a remote-desktop request and asks
//! the user at every key. Keys go to the focused window, so before a key goes down the MyWhoosh
//! window (X11, under Proton) is brought to the front through the window manager; clicking
//! OsmolControl's overlay would otherwise leave the keys there.
//!
//! Key names (see [`bike_core::keysym`]) are physical keys of a US keyboard; "u", "7" and the
//! arrows sit in the same place on AZERTY and QWERTY. Writing to `/dev/uinput` needs the udev
//! rule `packaging/linux/60-osmolcontrol-uinput.rules`, which `install.sh` installs.
use anyhow::{Result, anyhow};
use std::time::Duration;

/// How long a tap holds its key: games read the keyboard once per frame.
const TAP: Duration = Duration::from_millis(60);
/// The window the keys are meant for, by the start of its title.
const APP_TITLE: &str = "MyWhoosh";
/// How long to wait for the window manager to bring the app to the front.
const FOCUS_WAIT: Duration = Duration::from_millis(300);
const FOCUS_POLL: Duration = Duration::from_millis(20);
/// A new input device is announced to the desktop asynchronously; keys sent before it is
/// listening are lost.
const DEVICE_SETTLE: Duration = Duration::from_millis(300);
/// What to run once when `/dev/uinput` is not writable.
pub const UINPUT_FIX: &str = "echo 'KERNEL==\"uinput\", SUBSYSTEM==\"misc\", TAG+=\"uaccess\", \
     OPTIONS+=\"static_node=uinput\"' | sudo tee /etc/udev/rules.d/60-osmolcontrol-uinput.rules \
     && sudo udevadm control --reload && sudo udevadm trigger --name-match=uinput";

/// The Linux input key code for a key name, as on a US keyboard.
pub fn key_code(name: &str) -> Option<u16> {
    const LETTERS: [u16; 26] = [
        30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17,
        45, 21, 44,
    ];
    let named = [
        ("Left", 105),
        ("Right", 106),
        ("Up", 103),
        ("Down", 108),
        ("space", 57),
        ("Return", 28),
        ("Escape", 1),
        ("Tab", 15),
    ];
    if let Some((_, code)) = named.iter().find(|(n, _)| *n == name) {
        return Some(*code);
    }
    match name.as_bytes() {
        [c @ b'a'..=b'z'] => LETTERS.get(usize::from(c - b'a')).copied(),
        // KEY_1 = 2 … KEY_9 = 10, KEY_0 = 11.
        [b'0'] => Some(11),
        [c @ b'1'..=b'9'] => Some(u16::from(c - b'1') + 2),
        _ => None,
    }
}

/// Connects on first use, so a ride without key buttons never creates a device.
#[derive(Default)]
pub struct Keyboard {
    device: Option<platform::VirtualKeyboard>,
    focus: Option<platform::Focus>,
    /// Keys pressed and not yet released, to release when the controller goes away.
    held: Vec<String>,
}

impl Keyboard {
    pub async fn down(&mut self, name: &str) -> Result<()> {
        let code = code(name)?;
        self.ready().await?;
        self.bring_app_forward().await;
        self.send(code, true)?;
        if !self.held.iter().any(|k| k == name) {
            self.held.push(name.to_owned());
        }
        Ok(())
    }

    pub fn up(&mut self, name: &str) -> Result<()> {
        self.held.retain(|k| k != name);
        self.send(code(name)?, false)
    }

    pub async fn tap(&mut self, name: &str) -> Result<()> {
        let code = code(name)?;
        self.ready().await?;
        self.bring_app_forward().await;
        self.send(code, true)?;
        tokio::time::sleep(TAP).await;
        self.send(code, false)
    }

    /// Release every key still held, e.g. steering when the controller disconnects mid-turn.
    pub fn release_all(&mut self) {
        for name in std::mem::take(&mut self.held) {
            if let Err(e) = code(&name).and_then(|c| self.send(c, false)) {
                tracing::warn!(key = %name, error = %e, "could not release key");
            }
        }
    }

    /// Create the virtual keyboard on first use and give the desktop time to adopt it.
    async fn ready(&mut self) -> Result<()> {
        if self.device.is_none() {
            self.device = Some(platform::VirtualKeyboard::create()?);
            tokio::time::sleep(DEVICE_SETTLE).await;
        }
        Ok(())
    }

    fn send(&mut self, code: u16, press: bool) -> Result<()> {
        let device = self
            .device
            .as_mut()
            .ok_or_else(|| anyhow!("no virtual keyboard"))?;
        let result = device.send(code, press);
        if result.is_err() {
            // Recreated on the next key.
            self.device = None;
        }
        result
    }

    /// Activate the MyWhoosh window if another one has the focus, as a taskbar click would.
    /// Without a MyWhoosh window the keys go to the focused one; failures only cost the focus.
    async fn bring_app_forward(&mut self) {
        let result = async {
            if self.focus.is_none() {
                self.focus = Some(platform::Focus::connect()?);
            }
            let focus = self.focus.as_ref().ok_or_else(|| anyhow!("no display"))?;
            let Some(app) = focus.app_window(APP_TITLE)? else {
                return Ok::<_, anyhow::Error>(());
            };
            if focus.active_window()? == app {
                return Ok(());
            }
            focus.activate(app)?;
            let mut waited = Duration::ZERO;
            while waited < FOCUS_WAIT {
                tokio::time::sleep(FOCUS_POLL).await;
                waited += FOCUS_POLL;
                if focus.active_window()? == app {
                    tracing::debug!("brought {APP_TITLE} to the front for a controller key");
                    return Ok(());
                }
            }
            tracing::warn!(
                "{APP_TITLE} did not come to the front; the key goes to the focused window"
            );
            Ok(())
        }
        .await;
        if let Err(e) = result {
            // A display that went away is reconnected next time.
            self.focus = None;
            tracing::debug!(error = %e, "could not bring the app to the front");
        }
    }
}

fn code(name: &str) -> Result<u16> {
    key_code(name).ok_or_else(|| anyhow!("unknown key {name:?}"))
}

#[cfg(target_os = "linux")]
mod platform {
    use anyhow::{Context, Result, anyhow, bail};
    use evdev::uinput::VirtualDevice;
    use evdev::{AttributeSet, KeyCode, KeyEvent};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{
        AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, Window,
    };
    use x11rb::rust_connection::RustConnection;

    /// A keyboard that can type only the keys controller profiles may name.
    pub struct VirtualKeyboard {
        device: VirtualDevice,
    }

    impl VirtualKeyboard {
        pub fn create() -> Result<Self> {
            let mut keys = AttributeSet::<KeyCode>::new();
            for code in (1..=57).chain([103, 105, 106, 108]) {
                keys.insert(KeyCode::new(code));
            }
            let builder = match VirtualDevice::builder() {
                Ok(b) => b,
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => bail!(
                    "no permission to create a virtual keyboard (/dev/uinput); run once: {}",
                    super::UINPUT_FIX
                ),
                Err(e) => return Err(e).context("open /dev/uinput"),
            };
            let device = builder
                .name("OsmolControl controller keys")
                .with_keys(&keys)
                .context("virtual keyboard keys")?
                .build()
                .context("create the virtual keyboard")?;
            Ok(Self { device })
        }

        pub fn send(&mut self, code: u16, press: bool) -> Result<()> {
            let event = *KeyEvent::new(KeyCode::new(code), i32::from(press));
            self.device
                .emit(&[event])
                .context("type on the virtual keyboard")
        }
    }

    /// The X11 window manager, through which the MyWhoosh window is brought to the front.
    pub struct Focus {
        conn: RustConnection,
        root: Window,
    }

    impl Focus {
        pub fn connect() -> Result<Self> {
            let (conn, screen) =
                x11rb::connect(None).context("connect to the X11 display (DISPLAY)")?;
            let root = conn
                .setup()
                .roots
                .get(screen)
                .map(|s| s.root)
                .ok_or_else(|| anyhow!("no X11 screen {screen}"))?;
            Ok(Self { conn, root })
        }

        fn atom(&self, name: &str) -> Result<u32> {
            Ok(self.conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
        }

        fn title(&self, window: Window) -> Result<String> {
            let (name, utf8) = (self.atom("_NET_WM_NAME")?, self.atom("UTF8_STRING")?);
            let net = self
                .conn
                .get_property(false, window, name, utf8, 0, 256)?
                .reply()?;
            if !net.value.is_empty() {
                return Ok(String::from_utf8_lossy(&net.value).into_owned());
            }
            let legacy = self
                .conn
                .get_property(false, window, AtomEnum::WM_NAME, AtomEnum::ANY, 0, 256)?
                .reply()?;
            Ok(String::from_utf8_lossy(&legacy.value).into_owned())
        }

        /// The first managed window whose title starts with `prefix`.
        pub fn app_window(&self, prefix: &str) -> Result<Option<Window>> {
            let list = self.atom("_NET_CLIENT_LIST")?;
            let reply = self
                .conn
                .get_property(false, self.root, list, AtomEnum::WINDOW, 0, 1024)?
                .reply()?;
            let windows: Vec<Window> = reply.value32().into_iter().flatten().collect();
            for window in windows {
                if self.title(window)?.starts_with(prefix) {
                    return Ok(Some(window));
                }
            }
            Ok(None)
        }

        pub fn active_window(&self) -> Result<Window> {
            let active = self.atom("_NET_ACTIVE_WINDOW")?;
            let reply = self
                .conn
                .get_property(false, self.root, active, AtomEnum::WINDOW, 0, 1)?
                .reply()?;
            Ok(reply.value32().and_then(|mut v| v.next()).unwrap_or(0))
        }

        /// Ask the window manager to activate `window`, as a pager or taskbar does (source 2),
        /// which window managers honour without focus-stealing checks.
        pub fn activate(&self, window: Window) -> Result<()> {
            let active = self.atom("_NET_ACTIVE_WINDOW")?;
            let event = ClientMessageEvent::new(32, window, active, [2, 0, 0, 0, 0]);
            self.conn.send_event(
                false,
                self.root,
                EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT,
                event,
            )?;
            self.conn.flush()?;
            Ok(())
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use anyhow::{Result, bail};

    pub struct VirtualKeyboard;

    impl VirtualKeyboard {
        pub fn create() -> Result<Self> {
            bail!("controller keys for the trainer app are only available on Linux for now")
        }

        pub fn send(&mut self, _code: u16, _press: bool) -> Result<()> {
            Ok(())
        }
    }

    pub struct Focus;

    impl Focus {
        pub fn connect() -> Result<Self> {
            bail!("no window manager access on this system")
        }

        pub fn app_window(&self, _prefix: &str) -> Result<Option<u32>> {
            Ok(None)
        }

        pub fn active_window(&self) -> Result<u32> {
            Ok(0)
        }

        pub fn activate(&self, _window: u32) -> Result<()> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unknown_keys_are_refused_before_creating_a_device() {
        let mut k = Keyboard::default();
        assert!(k.down("Gauche").await.is_err());
        assert!(k.device.is_none());
        assert!(k.held.is_empty());
    }

    #[test]
    fn key_names_map_to_us_keyboard_codes() {
        // linux/input-event-codes.h
        assert_eq!(key_code("a"), Some(30));
        assert_eq!(key_code("h"), Some(35));
        assert_eq!(key_code("q"), Some(16));
        assert_eq!(key_code("z"), Some(44));
        assert_eq!(key_code("1"), Some(2));
        assert_eq!(key_code("7"), Some(8));
        assert_eq!(key_code("0"), Some(11));
        assert_eq!(key_code("Left"), Some(105));
        assert_eq!(key_code("Right"), Some(106));
        assert_eq!(key_code("Return"), Some(28));
        assert_eq!(key_code("H"), None);
    }

    #[test]
    fn every_profile_key_name_has_a_code() {
        let names = ('a'..='z').chain('0'..='9').map(String::from).chain(
            [
                "Left", "Right", "Up", "Down", "space", "Return", "Escape", "Tab",
            ]
            .map(String::from),
        );
        for name in names {
            assert!(bike_core::keysym(&name).is_some(), "{name}");
            let code = key_code(&name).unwrap_or_else(|| panic!("{name}"));
            // The virtual keyboard declares codes 1-57 and the four arrows.
            assert!(
                (1..=57).contains(&code) || [103, 105, 106, 108].contains(&code),
                "{name}"
            );
        }
    }
}
