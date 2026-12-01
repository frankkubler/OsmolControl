//! Transport-independent lifecycle and exact packet mapping.
use bike_protocol::Action;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, time::Duration};

/// User-visible product name (also advertised to MyWhoosh). The command stays `bikectl`.
pub const APP_NAME: &str = "OsmolControl";

/// A known controller: how to recognise it in a scan and how to decode its button messages.
/// Built-in profiles come from [`builtin_controllers`]; users add more as JSON (same fields),
/// usually written by the app's "learn a controller" step ([`learn_profile`]).
///
/// Buttons are decoded one of two ways: `shift_up_hex`/`shift_down_hex` for controllers that send
/// one fixed message per click, or `buttons` for controllers that report which buttons are down.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ControllerProfile {
    pub label: String,
    /// Advertised local-name prefixes, ignoring case; vendor names often end in a per-unit serial.
    #[serde(default)]
    pub name_prefixes: Vec<String>,
    /// Advertised service UUIDs, for controllers whose name varies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<String>,
    /// Manufacturer data the advertisement must also carry, for devices that share a name and
    /// services with others (the two pucks of a Zwift Click V2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manufacturer: Option<ManufacturerData>,
    pub characteristic: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shift_up_hex: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shift_down_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buttons: Option<ButtonMap>,
    /// A message written once subscribed, for controllers that stay silent until greeted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handshake: Option<Handshake>,
    /// Where the frames come from (a capture, a document); optional for user profiles.
    #[serde(default)]
    pub evidence: String,
}
/// Manufacturer-specific advertisement data: the Bluetooth company identifier and the first
/// bytes of its data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ManufacturerData {
    pub company: u16,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub data_prefix_hex: String,
}
impl ManufacturerData {
    fn matches(&self, advertised: &HashMap<u16, Vec<u8>>) -> bool {
        let Ok(prefix) = bike_protocol::unhex(&self.data_prefix_hex) else {
            return false;
        };
        advertised
            .get(&self.company)
            .is_some_and(|data| data.starts_with(&prefix))
    }
}
/// The one write a controller connection makes: `hex`, written to a vendor-specific
/// `characteristic` once the button characteristic and every `replies` characteristic are
/// subscribed. The BLE layer refuses standard Bluetooth characteristics (a trainer's control
/// point), so a profile can never steer a trainer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Handshake {
    pub characteristic: String,
    pub hex: String,
    /// Characteristics the device answers on, subscribed before writing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<String>,
}
impl Handshake {
    fn frame(&self) -> Result<HandshakeFrame, String> {
        let bytes = bike_protocol::unhex(&self.hex).map_err(|e| format!("handshake: {e}"))?;
        if bytes.is_empty() {
            return Err("handshake: hex must not be empty".into());
        }
        Ok(HandshakeFrame {
            characteristic: self.characteristic.clone(),
            bytes,
            replies: self.replies.clone(),
        })
    }
}
/// A [`Handshake`] with its bytes decoded, carried by a [`PacketMap`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandshakeFrame {
    pub characteristic: String,
    pub bytes: Vec<u8>,
    pub replies: Vec<String>,
}
/// Button-state decoding: a press is a button going from released to pressed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ButtonMap {
    pub shift_up: Vec<ButtonBits>,
    pub shift_down: Vec<ButtonBits>,
    /// The first message after connecting is the resting state, never a press.
    #[serde(default)]
    pub ignore_first_frame: bool,
}
/// One button, as bits of the message counted from its first byte.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ButtonBits {
    pub mask: String,
    /// Pressed when the masked bits equal this (same length as `mask`); without it, pressed
    /// when any masked bit is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}
impl ControllerProfile {
    /// Whether an advertisement is this controller: its name or a service, and the
    /// manufacturer data when the profile asks for it.
    pub fn matches(
        &self,
        name: &str,
        services: &[String],
        manufacturer: &HashMap<u16, Vec<u8>>,
    ) -> bool {
        let name = name.to_lowercase();
        let identified = self
            .name_prefixes
            .iter()
            .any(|p| !p.is_empty() && name.starts_with(&p.to_lowercase()))
            || self
                .services
                .iter()
                .any(|s| services.iter().any(|a| a.eq_ignore_ascii_case(s)));
        identified
            && self
                .manufacturer
                .as_ref()
                .is_none_or(|m| m.matches(manufacturer))
    }
    /// Whether the profile can be used: a label, something to match and a valid decoder.
    pub fn check(&self) -> Result<(), String> {
        if self.label.trim().is_empty() {
            return Err("every controller needs a label".into());
        }
        if self
            .name_prefixes
            .iter()
            .chain(&self.services)
            .all(|n| n.trim().is_empty())
        {
            return Err(format!("{}: name_prefixes must not be empty", self.label));
        }
        if let Some(m) = &self.manufacturer {
            bike_protocol::unhex(&m.data_prefix_hex)
                .map_err(|e| format!("{}: manufacturer data_prefix_hex: {e}", self.label))?;
        }
        self.packet_map()
            .map(|_| ())
            .map_err(|e| format!("{}: {e}", self.label))
    }
    pub fn packet_map(&self) -> Result<PacketMap, String> {
        let evidence = if self.evidence.trim().is_empty() {
            format!("user profile {}", self.label)
        } else {
            self.evidence.clone()
        };
        let handshake = self.handshake.as_ref().map(Handshake::frame).transpose()?;
        let map = match &self.buttons {
            None => PacketMap::new(ControllerMap {
                characteristic: self.characteristic.clone(),
                shift_up_hex: self.shift_up_hex.clone(),
                shift_down_hex: self.shift_down_hex.clone(),
                evidence,
            }),
            Some(_) if !self.shift_up_hex.is_empty() || !self.shift_down_hex.is_empty() => {
                Err("use either buttons or shift_up_hex/shift_down_hex, not both".into())
            }
            Some(b) => {
                let parse = |list: &[ButtonBits]| -> Result<Vec<Bits>, String> {
                    if list.is_empty() {
                        return Err("buttons need at least one shift_up and shift_down".into());
                    }
                    list.iter().map(Bits::new).collect()
                };
                Ok(PacketMap {
                    characteristic: self.characteristic.clone(),
                    decoder: Decoder::Buttons {
                        up: parse(&b.shift_up)?,
                        down: parse(&b.shift_down)?,
                        ignore_first: b.ignore_first_frame,
                        seen: false,
                    },
                    handshake: None,
                })
            }
        }?;
        Ok(PacketMap { handshake, ..map })
    }
}
/// Pressed when byte `byte` equals `value`.
fn byte_is(byte: usize, value: u8) -> ButtonBits {
    ButtonBits {
        mask: format!("{}ff", "00".repeat(byte)),
        value: Some(format!("{}{value:02x}", "00".repeat(byte))),
    }
}
/// Pressed when any bit of `mask` is set in byte `byte`.
fn bit(byte: usize, mask: u8) -> ButtonBits {
    ButtonBits {
        mask: format!("{}{mask:02x}", "00".repeat(byte)),
        value: None,
    }
}
/// Built-in controllers. Add an entry only from a labelled capture or a documented protocol.
pub fn builtin_controllers() -> Vec<ControllerProfile> {
    vec![
        ControllerProfile {
            label: "ThinkRider virtual shifter (V100, VS100, VS200)".into(),
            // Every model advertises "THINK VS01-<serial>"; the V100 was captured, the VS200 frames
            // are the same in OpenBikeControl's BikeControl.
            name_prefixes: vec!["Think VS".into()],
            services: Vec::new(),
            characteristic: "0000fea1-0000-1000-8000-00805f9b34fb".into(),
            // The button printed '+' sends f3050301fc (shift up, harder gear).
            shift_up_hex: "f3050301fc".into(),
            shift_down_hex: "f3050300fb".into(),
            buttons: None,
            manufacturer: None,
            handshake: None,
            evidence: "docs/devices/v100.md (captures, fw V1.0.5)".into(),
        },
        ControllerProfile {
            label: "CYCPLUS BC2 virtual shifter".into(),
            name_prefixes: vec!["CYCPLUS BC2".into()],
            services: Vec::new(),
            // Nordic UART TX; 8-byte frames, byte 6 = up and byte 7 = down: 0x01 pressed, 0x03 idle.
            characteristic: "6e400003-b5a3-f393-e0a9-e50e24dcca9e".into(),
            shift_up_hex: String::new(),
            shift_down_hex: String::new(),
            buttons: Some(ButtonMap {
                shift_up: vec![byte_is(6, 0x01)],
                shift_down: vec![byte_is(7, 0x01)],
                ignore_first_frame: false,
            }),
            manufacturer: None,
            handshake: None,
            evidence: "protocol as in OpenBikeControl's BikeControl (cycplus_bc2)".into(),
        },
        ControllerProfile {
            label: "Elite Square (shift levers)".into(),
            name_prefixes: vec!["SQUARE".into()],
            services: vec!["347b0001-7635-408b-8918-8ff3949ce592".into()],
            // Bytes 3-6 are a button bitmask; shift 1 on either side is harder, shift 2 easier.
            characteristic: "347b0043-7635-408b-8918-8ff3949ce592".into(),
            shift_up_hex: String::new(),
            shift_down_hex: String::new(),
            buttons: Some(ButtonMap {
                shift_up: vec![bit(6, 0x02), bit(4, 0x02)],
                shift_down: vec![bit(6, 0x01), bit(4, 0x01)],
                ignore_first_frame: true,
            }),
            manufacturer: None,
            handshake: None,
            evidence: "protocol as in OpenBikeControl's BikeControl (elite_square)".into(),
        },
        ControllerProfile {
            label: "Shimano Di2 (D-Fly channel 1 harder, 2 easier)".into(),
            name_prefixes: vec!["RDR".into()],
            services: vec![
                "000018ef-5348-494d-414e-4f5f424c4500".into(),
                "000018ff-5348-494d-414e-4f5f424c4500".into(),
            ],
            // Indications: byte 0, then one byte per D-Fly channel; 0x10 short, 0x20 long and
            // 0x40 double press.
            characteristic: "00002ac2-5348-494d-414e-4f5f424c4500".into(),
            shift_up_hex: String::new(),
            shift_down_hex: String::new(),
            buttons: Some(ButtonMap {
                shift_up: vec![bit(1, 0x70)],
                shift_down: vec![bit(2, 0x70)],
                ignore_first_frame: true,
            }),
            manufacturer: None,
            handshake: None,
            evidence: "protocol as in OpenBikeControl's BikeControl (shimano_di2)".into(),
        },
        zwift_click_v2_right(),
    ]
}
/// Zwift's vendor characteristics: `00000002` async (notify), `00000003` sync RX (write) and
/// `00000004` sync TX (indicate), under the Zwift service FC82.
fn zwift_characteristic(n: u8) -> String {
    format!("0000000{n}-19ca-4651-86e5-fa29dcdd09d1")
}
/// The right puck of a Zwift Click V2. Zwift locks only the left puck to its own app; the right
/// one answers a plain "RideOn" and then reports its buttons, so its "+" shifts harder and "B"
/// easier with no Zwift account. Both pucks are named "Zwift Click" and advertise FC82; the
/// first byte of Zwift's manufacturer data (company 0x094A) tells them apart: 0x0A right,
/// 0x0B left.
///
/// Button frames on the async characteristic: `23 08 <varint>`, the varint a bitmap where a
/// pressed button reads 0. At rest it is `ff ff ff ff 0f`, five bytes, so every bit has a fixed
/// place: "+" is bit 0x1000 (frame byte 3, 0x20), "B" bit 0x20 (frame byte 2, 0x20).
fn zwift_click_v2_right() -> ControllerProfile {
    // Pressed when the frame starts 23 08 and the masked bit (byte `byte`, `mask`) is clear.
    let pressed = |byte: usize, mask: u8| ButtonBits {
        mask: format!("ffff{}{mask:02x}", "00".repeat(byte - 2)),
        value: Some(format!("2308{}00", "00".repeat(byte - 2))),
    };
    ControllerProfile {
        label: "Zwift Click V2, right puck (+ harder, B easier)".into(),
        name_prefixes: vec!["Zwift Click".into()],
        services: vec!["0000fc82-0000-1000-8000-00805f9b34fb".into()],
        manufacturer: Some(ManufacturerData {
            company: 0x094a,
            data_prefix_hex: "0a".into(),
        }),
        characteristic: zwift_characteristic(2),
        shift_up_hex: String::new(),
        shift_down_hex: String::new(),
        buttons: Some(ButtonMap {
            shift_up: vec![pressed(3, 0x20)],
            shift_down: vec![pressed(2, 0x20)],
            ignore_first_frame: false,
        }),
        handshake: Some(Handshake {
            characteristic: zwift_characteristic(3),
            // "RideOn" 02 03; the puck answers the same bytes on sync TX.
            hex: "526964654f6e0203".into(),
            replies: vec![zwift_characteristic(4)],
        }),
        evidence: "docs/devices/zwift-click-v2.md (capture of a right puck, 2026-12-01); \
                   protocol as in OpenBikeControl's BikeControl (zwift_clickv2)"
            .into(),
    }
}
/// Parse user profiles (a JSON array of [`ControllerProfile`]) and check each can decode.
pub fn parse_controllers(json: &str) -> Result<Vec<ControllerProfile>, String> {
    let profiles: Vec<ControllerProfile> =
        serde_json::from_str(json).map_err(|e| format!("invalid controller profiles: {e}"))?;
    for p in &profiles {
        p.check()?;
    }
    Ok(profiles)
}
/// The first profile matching the advertised name or services (and manufacturer data, for
/// profiles that ask for it).
pub fn controller_profile<'a>(
    profiles: &'a [ControllerProfile],
    name: &str,
    services: &[String],
    manufacturer: &HashMap<u16, Vec<u8>>,
) -> Option<&'a ControllerProfile> {
    profiles
        .iter()
        .find(|p| p.matches(name, services, manufacturer))
}

/// A name prefix for a learned controller: the advertised name without its trailing serial
/// ("Think VS01-0001234" gives "Think VS").
pub fn name_prefix(name: &str) -> String {
    let trimmed = name
        .trim_end_matches(|c: char| c.is_ascii_digit() || " -_:#".contains(c))
        .to_owned();
    if trimmed.trim().is_empty() {
        name.to_owned()
    } else {
        trimmed
    }
}

/// Messages received while the user pressed one button several times: (characteristic, bytes).
pub type Presses = [(String, Vec<u8>)];

/// Build a click-frame profile from presses of the harder (`up`) and easier (`down`) buttons:
/// on one characteristic, a message repeated during one step and never sent in the other.
/// Controllers that change every message (counters, encryption) cannot be learned this way.
pub fn learn_profile(
    label: &str,
    name: &str,
    up: &Presses,
    down: &Presses,
) -> Result<ControllerProfile, String> {
    if up.is_empty() || down.is_empty() {
        let step = if up.is_empty() { "harder" } else { "easier" };
        return Err(format!(
            "Nothing arrived while pressing the {step} button. Is this the right device?"
        ));
    }
    let mut found = None;
    let mut characteristics: Vec<&str> = up.iter().map(|(c, _)| c.as_str()).collect();
    characteristics.sort_unstable();
    characteristics.dedup();
    for c in characteristics {
        if let (Some((u, nu)), Some((d, nd))) = (repeated(c, up, down), repeated(c, down, up)) {
            // Prefer the characteristic whose frames repeated most reliably.
            if found.as_ref().is_none_or(|(_, _, _, n)| nu.min(nd) > *n) {
                found = Some((c, u, d, nu.min(nd)));
            }
        }
    }
    let Some((characteristic, up, down, _)) = found else {
        return Err(
            "No message repeated with each press. Press each button at least three \
             times, one press at a time. If it still fails, this controller changes its messages \
             with every press and needs built-in support."
                .into(),
        );
    };
    let profile = ControllerProfile {
        label: label.trim().to_owned(),
        name_prefixes: vec![name_prefix(name)],
        services: Vec::new(),
        characteristic: characteristic.to_owned(),
        shift_up_hex: bike_protocol::hex(up),
        shift_down_hex: bike_protocol::hex(down),
        buttons: None,
        manufacturer: None,
        handshake: None,
        evidence: format!("learned in {APP_NAME} from {name}"),
    };
    profile.check()?;
    Ok(profile)
}

/// The most repeated message on `c` in `this` step that never occurs in `other`.
fn repeated<'a>(c: &str, this: &'a Presses, other: &Presses) -> Option<(&'a [u8], usize)> {
    let mut counts: Vec<(&[u8], usize)> = Vec::new();
    for (_, bytes) in this.iter().filter(|(ch, b)| ch == c && !b.is_empty()) {
        if other.iter().any(|(ch, b)| ch == c && b == bytes) {
            continue;
        }
        match counts.iter_mut().find(|(b, _)| *b == bytes.as_slice()) {
            Some((_, n)) => *n += 1,
            None => counts.push((bytes, 1)),
        }
    }
    counts
        .into_iter()
        .filter(|&(_, n)| n >= 2)
        .max_by_key(|&(_, n)| n)
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ControllerMap {
    pub characteristic: String,
    pub shift_up_hex: String,
    pub shift_down_hex: String,
    /// Capture-backed documentation reference, required to avoid implicit VS200 assumptions.
    pub evidence: String,
}
/// Decodes one controller's messages. Button-state decoding remembers which buttons are down,
/// so use a fresh clone per connection.
#[derive(Debug, Clone)]
pub struct PacketMap {
    pub characteristic: String,
    decoder: Decoder,
    /// Written once the controller is subscribed; see [`Handshake`].
    pub handshake: Option<HandshakeFrame>,
}
#[derive(Debug, Clone)]
enum Decoder {
    Frames {
        up: Vec<u8>,
        down: Vec<u8>,
    },
    Buttons {
        up: Vec<Bits>,
        down: Vec<Bits>,
        ignore_first: bool,
        seen: bool,
    },
}
#[derive(Debug, Clone)]
struct Bits {
    mask: Vec<u8>,
    value: Option<Vec<u8>>,
    held: bool,
}
impl Bits {
    fn new(b: &ButtonBits) -> Result<Self, String> {
        let mask = bike_protocol::unhex(&b.mask).map_err(|e| e.to_string())?;
        if mask.iter().all(|&m| m == 0) {
            return Err("button mask must have a bit set".into());
        }
        let value = b
            .value
            .as_deref()
            .map(bike_protocol::unhex)
            .transpose()
            .map_err(|e| e.to_string())?;
        if value.as_ref().is_some_and(|v| v.len() != mask.len()) {
            return Err("button value must be as long as its mask".into());
        }
        Ok(Self {
            mask,
            value,
            held: false,
        })
    }
    fn pressed(&self, bytes: &[u8]) -> bool {
        if bytes.len() < self.mask.len() {
            return false;
        }
        let mut masked = bytes.iter().zip(&self.mask).map(|(b, m)| b & m);
        match &self.value {
            Some(v) => masked.eq(v.iter().copied()),
            None => masked.any(|b| b != 0),
        }
    }
}
impl PacketMap {
    /// Subscribe for capture only; no byte sequence can trigger an action.
    pub fn capture(characteristic: String) -> Self {
        Self {
            characteristic,
            decoder: Decoder::Frames {
                up: Vec::new(),
                down: Vec::new(),
            },
            handshake: None,
        }
    }
    pub fn new(config: ControllerMap) -> Result<Self, String> {
        if config.evidence.trim().is_empty() {
            return Err("mapping requires an evidence reference".into());
        }
        let up = bike_protocol::unhex(&config.shift_up_hex).map_err(|e| e.to_string())?;
        let down = bike_protocol::unhex(&config.shift_down_hex).map_err(|e| e.to_string())?;
        if up.is_empty() || down.is_empty() || up == down {
            return Err("up/down patterns must be distinct and nonempty".into());
        }
        Ok(Self {
            characteristic: config.characteristic,
            decoder: Decoder::Frames { up, down },
            handshake: None,
        })
    }
    /// Click frames: each matching packet is one click. Button states: one click per button
    /// that went down in this packet (up wins if both did).
    pub fn decode(&mut self, bytes: &[u8]) -> Option<Action> {
        match &mut self.decoder {
            Decoder::Frames { up, down } => {
                if !up.is_empty() && bytes == up.as_slice() {
                    Some(Action::ShiftUp)
                } else if !down.is_empty() && bytes == down.as_slice() {
                    Some(Action::ShiftDown)
                } else {
                    None
                }
            }
            Decoder::Buttons {
                up,
                down,
                ignore_first,
                seen,
            } => {
                let resting = *ignore_first && !*seen;
                *seen = true;
                let mut action = None;
                let buttons = up
                    .iter_mut()
                    .map(|b| (b, Action::ShiftUp))
                    .chain(down.iter_mut().map(|b| (b, Action::ShiftDown)));
                for (button, a) in buttons {
                    let now = button.pressed(bytes);
                    if now && !button.held && !resting && action.is_none() {
                        action = Some(a);
                    }
                    button.held = now;
                }
                action
            }
        }
    }
}
#[derive(Debug, Default)]
pub struct RetryBudget {
    failures: u32,
}
impl RetryBudget {
    pub fn next_delay(&mut self) -> Option<Duration> {
        if self.failures >= 5 {
            return None;
        }
        let seconds = 1u64 << self.failures;
        self.failures += 1;
        Some(Duration::from_secs(seconds))
    }
    /// Reset only after a stable connected period, not an immediate reconnect/flap.
    pub fn stable(&mut self) {
        self.failures = 0;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_retries() {
        let mut b = RetryBudget::default();
        let mut got = vec![];
        while let Some(d) = b.next_delay() {
            got.push(d.as_secs());
        }
        assert_eq!(got, vec![1, 2, 4, 8, 16]);
        b.stable();
        assert_eq!(b.next_delay(), Some(Duration::from_secs(1)));
    }
    #[test]
    fn map_is_explicit() {
        let c = ControllerMap {
            characteristic: "test".into(),
            shift_up_hex: "01".into(),
            shift_down_hex: "01".into(),
            evidence: "synthetic fixture".into(),
        };
        assert!(PacketMap::new(c).is_err());
    }
    #[test]
    fn capture_never_generates_actions() {
        let mut m = PacketMap::capture("synthetic".into());
        assert_eq!(m.decode(&[]), None);
        assert_eq!(m.decode(&[1]), None);
    }
    #[test]
    fn mapping_preserves_distinct_clicks_and_ignores_unknown() {
        let c = ControllerMap {
            characteristic: "synthetic".into(),
            shift_up_hex: "aabb".into(),
            shift_down_hex: "ccdd".into(),
            evidence: "synthetic test".into(),
        };
        let Ok(mut m) = PacketMap::new(c) else {
            panic!("valid mapping rejected")
        };
        assert_eq!(m.decode(&[0xaa, 0xbb]), Some(Action::ShiftUp));
        assert_eq!(m.decode(&[0xaa, 0xbb]), Some(Action::ShiftUp));
        assert_eq!(m.decode(&[0xcc, 0xdd]), Some(Action::ShiftDown));
        assert_eq!(m.decode(&[0xaa]), None);
    }
    #[test]
    fn builtin_profiles_are_valid_and_matched_by_prefix() {
        let builtin = builtin_controllers();
        for p in &builtin {
            assert!(p.packet_map().is_ok(), "{}", p.label);
        }
        let Some(v100) = controller_profile(&builtin, "Think VS01-0001234", &[], &HashMap::new())
        else {
            panic!("V100 not matched")
        };
        assert!(v100.label.contains("V100") && v100.label.contains("VS200"));
        // The VS200 advertises the same name in capitals.
        assert_eq!(
            controller_profile(&builtin, "THINK VS01-0000285", &[], &HashMap::new())
                .map(|p| &p.label),
            Some(&v100.label)
        );
        assert!(
            controller_profile(&builtin, "Think X222- 0001234", &[], &HashMap::new()).is_none()
        );
        let Ok(mut m) = v100.packet_map() else {
            panic!("invalid V100 map")
        };
        assert_eq!(
            m.decode(&[0xf3, 0x05, 0x03, 0x00, 0xfb]),
            Some(Action::ShiftDown)
        );
    }
    #[test]
    fn user_profiles_parse_and_match_any_vendor() {
        let json = r#"[{"label": "Acme Shifter", "name_prefixes": ["ACME-"],
            "characteristic": "0000aaaa-0000-1000-8000-00805f9b34fb",
            "shift_up_hex": "0101", "shift_down_hex": "0102"}]"#;
        let Ok(profiles) = parse_controllers(json) else {
            panic!("valid profile rejected")
        };
        let Some(p) = controller_profile(&profiles, "ACME-42", &[], &HashMap::new()) else {
            panic!("user profile not matched")
        };
        let Ok(mut m) = p.packet_map() else {
            panic!("user profile map rejected")
        };
        assert_eq!(m.decode(&[0x01, 0x01]), Some(Action::ShiftUp));
        assert!(controller_profile(&profiles, "Other", &[], &HashMap::new()).is_none());
        let same_frames = json.replace("0102", "0101");
        assert!(parse_controllers(&same_frames).is_err());
        let no_prefix = json.replace(r#"["ACME-"]"#, "[]");
        assert!(parse_controllers(&no_prefix).is_err());
        assert!(parse_controllers(r#"[{"label": "x", "typo": 1}]"#).is_err());
    }
    #[test]
    fn captured_v100_clicks() {
        // Real FEA1 frames, V100 fw V1.0.5; see tests/fixtures/README.md.
        let c = ControllerMap {
            characteristic: "0000fea1-0000-1000-8000-00805f9b34fb".into(),
            shift_up_hex: "f3050300fb".into(),
            shift_down_hex: "f3050301fc".into(),
            evidence: "ride2-v100-fea1 capture".into(),
        };
        let Ok(mut m) = PacketMap::new(c) else {
            panic!("captured mapping rejected")
        };
        assert_eq!(
            m.decode(&[0xf3, 0x05, 0x03, 0x00, 0xfb]),
            Some(Action::ShiftUp)
        );
        assert_eq!(
            m.decode(&[0xf3, 0x05, 0x03, 0x01, 0xfc]),
            Some(Action::ShiftDown)
        );
        assert_eq!(m.decode(&[0xf3, 0x05, 0x03, 0x02, 0xfd]), None);
        assert_eq!(m.decode(&[0xf3, 0x05, 0x03, 0x00]), None);
    }

    fn builtin(label: &str) -> PacketMap {
        let Some(p) = builtin_controllers()
            .into_iter()
            .find(|p| p.label.starts_with(label))
        else {
            panic!("{label} not built in")
        };
        let Ok(m) = p.packet_map() else {
            panic!("{label} map rejected")
        };
        m
    }
    fn decode_all(m: &mut PacketMap, frames: &[&str]) -> Vec<Option<Action>> {
        frames
            .iter()
            .map(|f| m.decode(&bike_protocol::unhex(f).unwrap_or_default()))
            .collect()
    }
    /// Zwift's manufacturer data as each Click V2 puck advertised it in the 2026-12-01 capture.
    fn zwift_puck(first: u8) -> HashMap<u16, Vec<u8>> {
        HashMap::from([(0x094a, vec![first, 0x25, 0x25])])
    }
    #[test]
    fn zwift_click_v2_right_puck_only() {
        let profiles = builtin_controllers();
        let fc82 = vec!["0000fc82-0000-1000-8000-00805f9b34fb".to_owned()];
        let label = |m: &HashMap<u16, Vec<u8>>| {
            controller_profile(&profiles, "Zwift Click", &fc82, m).map(|p| p.label.clone())
        };
        assert!(label(&zwift_puck(0x0a)).is_some_and(|l| l.starts_with("Zwift Click V2")));
        // The left puck is locked to Zwift's app, and an unknown or missing payload is not it.
        assert_eq!(label(&zwift_puck(0x0b)), None);
        assert_eq!(label(&zwift_puck(0x09)), None);
        assert_eq!(label(&HashMap::new()), None);
        assert_eq!(label(&HashMap::from([(0x0059, vec![0x0a])])), None);
    }
    #[test]
    fn zwift_click_v2_plus_is_harder_and_b_easier() {
        let mut m = builtin("Zwift Click V2");
        // Captured from a right puck: "+" pressed (reported twice), released (repeated), "B",
        // then the two diamond buttons that do not shift.
        let got = decode_all(
            &mut m,
            &[
                "2308ffdfffff0f",
                "2308ffdfffff0f",
                "2308ffffffff0f",
                "2308ffffffff0f",
                "2308dfffffff0f",
                "2308ffffffff0f",
                "2308bfffffff0f",
                "2308fffeffff0f",
                "2308ffffffff0f",
                "2308ffdfffff0f",
            ],
        );
        assert_eq!(
            got,
            vec![
                Some(Action::ShiftUp),
                None,
                None,
                None,
                Some(Action::ShiftDown),
                None,
                None,
                None,
                None,
                Some(Action::ShiftUp),
            ]
        );
    }
    #[test]
    fn zwift_click_v2_ignores_other_messages() {
        let mut m = builtin("Zwift Click V2");
        // A different message type with the same bytes cleared, and short frames.
        let got = decode_all(&mut m, &["1908000000000f", "2308", "23", ""]);
        assert_eq!(got, vec![None, None, None, None]);
    }
    #[test]
    fn zwift_click_v2_greets_with_ride_on() {
        let m = builtin("Zwift Click V2");
        let Some(h) = &m.handshake else {
            panic!("the Click V2 needs its RideOn handshake")
        };
        assert_eq!(h.bytes, b"RideOn\x02\x03");
        assert_eq!(h.characteristic, "00000003-19ca-4651-86e5-fa29dcdd09d1");
        assert_eq!(h.replies, vec!["00000004-19ca-4651-86e5-fa29dcdd09d1"]);
        assert_eq!(m.characteristic, "00000002-19ca-4651-86e5-fa29dcdd09d1");
        // Profiles without a handshake keep none.
        assert!(builtin("CYCPLUS").handshake.is_none());
    }
    #[test]
    fn handshake_and_manufacturer_round_trip_and_are_checked() {
        let Some(click) = builtin_controllers()
            .into_iter()
            .find(|p| p.label.starts_with("Zwift Click V2"))
        else {
            panic!("Click V2 not built in")
        };
        let Ok(json) = serde_json::to_string(std::slice::from_ref(&click)) else {
            panic!("profile not serialisable")
        };
        assert_eq!(parse_controllers(&json), Ok(vec![click.clone()]));
        let bad_hex = ControllerProfile {
            handshake: Some(Handshake {
                hex: "52zz".into(),
                ..click
                    .handshake
                    .clone()
                    .unwrap_or_else(|| panic!("handshake"))
            }),
            ..click.clone()
        };
        assert!(bad_hex.check().is_err());
        let empty = ControllerProfile {
            handshake: Some(Handshake {
                hex: String::new(),
                characteristic: "00000003-19ca-4651-86e5-fa29dcdd09d1".into(),
                replies: Vec::new(),
            }),
            ..click.clone()
        };
        assert!(empty.check().is_err());
        let bad_prefix = ControllerProfile {
            manufacturer: Some(ManufacturerData {
                company: 0x094a,
                data_prefix_hex: "0".into(),
            }),
            ..click
        };
        assert!(bad_prefix.check().is_err());
    }
    #[test]
    fn cycplus_presses_are_button_downs() {
        let mut m = builtin("CYCPLUS");
        let (up, down) = (Some(Action::ShiftUp), Some(Action::ShiftDown));
        // Idle 03, pressed 01; byte 6 is up, byte 7 down. A held button reports again.
        let got = decode_all(
            &mut m,
            &[
                "feefffee02060103",
                "feefffee02060103",
                "feefffee02060303",
                "feefffee02060301",
                "feefffee02060303",
                "feefffee0206", // truncated: ignored
            ],
        );
        assert_eq!(got, vec![up, None, None, down, None, None]);
    }
    #[test]
    fn elite_square_ignores_resting_frame_and_maps_both_sides() {
        let mut m = builtin("Elite Square");
        let frame = |code: &str| format!("030153{code}0318f40101");
        let frames: Vec<String> = [
            "00000002", // already held when connecting: resting state
            "00000000", "00000002", // left shift 1
            "00000000", "00020000", // right shift 1
            "00010000", // right shift 2 replaces it
            "00000100", // d-pad left: not a shift
        ]
        .iter()
        .map(|c| frame(c))
        .collect();
        let refs: Vec<&str> = frames.iter().map(String::as_str).collect();
        assert_eq!(
            decode_all(&mut m, &refs),
            vec![
                None,
                None,
                Some(Action::ShiftUp),
                None,
                Some(Action::ShiftUp),
                Some(Action::ShiftDown),
                None
            ]
        );
    }
    #[test]
    fn di2_long_press_is_one_click_and_found_by_service() {
        let profiles = builtin_controllers();
        let service = "000018EF-5348-494D-414E-4F5F424C4500".to_owned();
        assert!(
            controller_profile(&profiles, "", &[service], &HashMap::new())
                .is_some_and(|p| p.label.starts_with("Shimano Di2"))
        );
        let mut m = builtin("Shimano Di2");
        let got = decode_all(
            &mut m,
            &[
                "00100000", // stale state from before the reconnect
                "00000000", "00100000", // channel 1 short press
                "00000000", "00200000", // channel 1 long press, then short while still held
                "00100000", "00000000", "00004000", // channel 2 double press
                "00000010", // channel 3: unmapped
            ],
        );
        assert_eq!(
            got,
            vec![
                None,
                None,
                Some(Action::ShiftUp),
                None,
                Some(Action::ShiftUp),
                None,
                None,
                Some(Action::ShiftDown),
                None
            ]
        );
    }
    #[test]
    fn user_button_profiles_are_checked() {
        let json = r#"[{"label": "Bits", "name_prefixes": ["B"], "characteristic": "x",
            "buttons": {"shift_up": [{"mask": "ffff80", "value": "000180"}],
                        "shift_down": [{"mask": "ffff80", "value": "800080"}]}}]"#;
        let Ok(profiles) = parse_controllers(json) else {
            panic!("valid button profile rejected")
        };
        let Ok(mut m) = profiles[0].packet_map() else {
            panic!("button map rejected")
        };
        // Pressed only with the top bit of byte 2; the low bits are a rolling counter.
        assert_eq!(
            decode_all(&mut m, &["0001e6", "000166", "0001e7", "80005e"]),
            vec![Some(Action::ShiftUp), None, Some(Action::ShiftUp), None]
        );
        assert_eq!(m.decode(&[0x80, 0x00, 0xdf]), Some(Action::ShiftDown));
        let both = json.replace(r#""buttons""#, r#""shift_up_hex": "01", "buttons""#);
        assert!(parse_controllers(&both).is_err());
        let short_value = json.replace(r#""value": "000180""#, r#""value": "01""#);
        assert!(parse_controllers(&short_value).is_err());
        let zero_mask = json.replace(r#""mask": "ffff80", "value": "000180""#, r#""mask": "00""#);
        assert!(parse_controllers(&zero_mask).is_err());
        let no_down = json.replace(r#"{"mask": "ffff80", "value": "800080"}"#, "");
        assert!(parse_controllers(&no_down).is_err());
    }
    #[test]
    fn learned_names_drop_the_serial() {
        assert_eq!(name_prefix("Think VS01-0001234"), "Think VS");
        assert_eq!(name_prefix("ACME Shifter 42"), "ACME Shifter");
        assert_eq!(name_prefix("Remote"), "Remote");
        assert_eq!(name_prefix("12345"), "12345");
    }
    fn presses(frames: &[(&str, &str)]) -> Vec<(String, Vec<u8>)> {
        frames
            .iter()
            .map(|(c, f)| ((*c).to_owned(), bike_protocol::unhex(f).unwrap_or_default()))
            .collect()
    }
    #[test]
    fn learning_finds_the_click_frames() {
        let (buttons, battery) = ("0000fea1", "00002a19");
        let up = presses(&[
            (battery, "5d"),
            (buttons, "f3050301fc"),
            (buttons, "f3050301fc"),
            (buttons, "f3050301fc"),
        ]);
        let down = presses(&[
            (buttons, "f3050300fb"),
            (battery, "5d"),
            (buttons, "f3050300fb"),
            (buttons, "f3050300fb"),
        ]);
        let Ok(p) = learn_profile(" My shifter ", "Think VS01-0001234", &up, &down) else {
            panic!("clean presses not learned")
        };
        assert_eq!(p.label, "My shifter");
        assert_eq!(p.name_prefixes, vec!["Think VS".to_owned()]);
        assert_eq!(p.characteristic, buttons);
        assert_eq!(
            (p.shift_up_hex.as_str(), p.shift_down_hex.as_str()),
            ("f3050301fc", "f3050300fb")
        );
        // The result round-trips through controllers.json.
        let json = serde_json::to_string(&vec![p.clone()]).unwrap_or_default();
        assert_eq!(parse_controllers(&json), Ok(vec![p]));
    }
    #[test]
    fn learning_press_release_controllers_uses_the_press_frame() {
        let (rx, idle) = ("6e400003", "feefffee02060303");
        let up = presses(&[
            (rx, "feefffee02060103"),
            (rx, idle),
            (rx, "feefffee02060103"),
            (rx, idle),
        ]);
        let down = presses(&[
            (rx, "feefffee02060301"),
            (rx, idle),
            (rx, "feefffee02060301"),
            (rx, idle),
        ]);
        let Ok(p) = learn_profile("BC2", "CYCPLUS BC2", &up, &down) else {
            panic!("press/release controller not learned")
        };
        assert_eq!(p.shift_up_hex, "feefffee02060103");
        assert_eq!(p.shift_down_hex, "feefffee02060301");
    }
    #[test]
    fn learning_rejects_changing_or_missing_messages() {
        let c = "0000aaaa";
        let counter_up = presses(&[(c, "0001e6"), (c, "0001e7"), (c, "0001e8")]);
        let counter_down = presses(&[(c, "8000e9"), (c, "8000ea"), (c, "8000eb")]);
        assert!(learn_profile("x", "X", &counter_up, &counter_down).is_err());
        assert!(learn_profile("x", "X", &[], &counter_down).is_err());
        let up = presses(&[(c, "01"), (c, "01")]);
        let down = presses(&[(c, "02"), (c, "02")]);
        assert!(learn_profile("x", "X", &up, &down).is_ok());
        assert!(learn_profile(" ", "X", &up, &down).is_err());
    }
    #[test]
    fn manual_examples_are_valid() {
        let manual = include_str!("../../../docs/MANUAL.md");
        let examples: Vec<&str> = manual
            .split("```json")
            .skip(1)
            .filter_map(|block| block.split("```").next())
            .collect();
        assert_eq!(examples.len(), 2);
        for json in &examples {
            assert!(parse_controllers(json).is_ok(), "{json}");
        }
        let Ok(di2) = parse_controllers(examples[1]) else {
            panic!("Di2 example rejected")
        };
        let Ok(mut m) = di2[0].packet_map() else {
            panic!("Di2 example map rejected")
        };
        assert_eq!(
            decode_all(
                &mut m,
                &["0000000000", "0000001000", "0000000000", "0000000020"]
            ),
            vec![None, Some(Action::ShiftUp), None, Some(Action::ShiftDown)]
        );
    }
}
