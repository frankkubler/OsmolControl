# Zwift Click V2: current evidence

## 2026-12-01 live capture (observed)

Setup: Linux, BlueZ 5.85, one Zwift Click V2 (two pucks). The probe used BlueZ over D-Bus.
Its only write was the handshake below, sent to the right puck. Raw captures are not published.

### Advertisement

Both pucks advertise the name **`Zwift Click`** and the Zwift service **FC82**
(`0000fc82-0000-1000-8000-00805f9b34fb`). Only Zwift's manufacturer data (company **0x094A**)
tells them apart, by its first byte:

| Puck | Manufacturer data |
| --- | --- |
| right (**+**, B, and the four-button diamond) | `0a …` |
| left | `0b …` |

The next two bytes repeated the last two bytes of each puck's Bluetooth address. No pairing was needed: BlueZ
reported `Paired: no`, and connecting to the asleep right puck took about 8 s after a button
press woke it.

### GATT (right puck)

| Service | Characteristics |
| --- | --- |
| 1800, 1801, 180A | standard |
| 180F Battery | 2A19 |
| FC82 (Zwift) | `00000002-19ca-4651-86e5-fa29dcdd09d1` notify (async: buttons); `00000003-…` write (sync RX); `00000004-…` read/indicate (sync TX) |

### Handshake (observed)

1. Subscribe to `00000002` (notify) and `00000004` (indicate).
2. Write `52 69 64 65 4f 6e 02 03` ("RideOn" 02 03) to `00000003`, without response.
3. The puck answers the same eight bytes on `00000004` within 0.2 s. From then on, button frames
   arrive on `00000002`.

Without the handshake the puck sends nothing.

### Button frames on `00000002` (observed)

Frames are `23 08 <varint>`. The varint is a button bitmap in which a **pressed** button reads 0.
At rest it is `ff ff ff ff 0f`, always five bytes, so every bit has a fixed byte.

| Physical button (right puck) | Frame while pressed | Bit |
| --- | --- | --- |
| **+** | `23 08 ff df ff ff 0f` | 0x1000 (frame byte 3, mask 0x20) |
| **B** | `23 08 df ff ff ff 0f` | 0x20 (frame byte 2, mask 0x20) |
| left of the diamond, as held | `23 08 bf ff ff ff 0f` | 0x40 |
| right of the diamond, as held | `23 08 ff fe ff ff 0f` | 0x80 |

- A press may be reported twice, about 0.2 s apart.
- The release `23 08 ff ff ff ff 0f` is repeated about ten times, 0.1 s apart. Button-state
  decoding counts one press per release-to-press change, so neither repeat adds a shift.
- After **3 minutes without any press**, the next press still arrived, with no disconnect.
  Longer idle periods are not measured yet.
- 2026-12-02 evening ride (observed): the Click's link was lost four times (6 to 18 minutes
  apart) and five reconnects in a row failed each time. The cause is not measured; the puck
  going to sleep after a quiet spell is the likely one. Before, that ended the whole ride
  ("reconnect budget exhausted"). Now OsmolControl logs it, keeps the ride going and scans
  again, so the next press brings the Click back.

### Left puck

Not used. Zwift locks it to its own app: until the Zwift app unlocks it, it hides its Zwift
service or restarts about every minute. OsmolControl matches only manufacturer data `0a`, so it
never connects to the left puck.

## Profile

The built-in profile is in `crates/bike-core/src/lib.rs` (`zwift_click_v2_right`): **+** is
harder and **B** easier. The three other buttons are `extra` buttons:

| Bit | Gesture | Does |
| --- | --- | --- |
| 0x40 (Y) | held | arrow Left held in MyWhoosh (steer left) |
| 0x80 (Z) | held | arrow Right held (steer right) |
| 0x10 (A) | tap | front shift in OsmolControl's gears (same cog, next chainring) |
| 0x10 (A) | long press (≥ 0.6 s) | key U: MyWhoosh shows or hides its interface |

A has no double press, so a tap shifts at once.

The keys come from a uinput virtual keyboard ("OsmolControl controller keys"). X11 XTEST was
tried first, but GNOME 50 on Wayland turns every XTEST input into a remote-desktop portal request
and showed its dialog at each press.

2026-12-02 live test (observed), uinput keys on a French AZERTY layout, MyWhoosh activated by the
probe without any click: **U** hid and then showed the interface. H, the arrow keys held 2 s,
A (typed on AZERTY's A key) and D held 2 s, and 7 showed no visible effect.

2026-12-03 (observed): during a ride, Y and Z make MyWhoosh show its left and right steering
arrows, so the arrow keys do steer (the earlier "no effect" was not watched for those arrows).
The digits 1 to 7, typed one by one while MyWhoosh had the focus, made no emote, although the
game's files name seven emotes (Peace, Wave, Fist pump, Dab, Elbow flick, Toast, Thumbs up)
and a radial emote menu. Emotes were dropped from the profile.

Before a key goes
down, OsmolControl asks the window manager to activate the window titled `MyWhoosh…`
(`_NET_ACTIVE_WINDOW`, pager source) if another one has the focus. Without that, a click on
OsmolControl's own overlay took the keys in the first live ride. Held keys are released when the
controller disconnects or the ride stops. `/dev/uinput` access comes from
`packaging/linux/60-osmolcontrol-uinput.rules`.

Every mask also requires the frame to start `23 08`, so other message types on the same
characteristic are never read as presses. The protocol facts match
OpenBikeControl's BikeControl (`zwift_clickv2`, `zwift_ride`, `constants`). No code was copied:
that project is under a non-commercial licence.
