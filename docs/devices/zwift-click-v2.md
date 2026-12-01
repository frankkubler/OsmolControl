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

### Left puck

Not used. Zwift locks it to its own app: until the Zwift app unlocks it, it hides its Zwift
service or restarts about every minute. OsmolControl matches only manufacturer data `0a`, so it
never connects to the left puck.

## Profile

The built-in profile is in `crates/bike-core/src/lib.rs` (`zwift_click_v2_right`): **+** is
harder and **B** easier. Both masks also require the frame to start `23 08`, so other message
types on the same characteristic are never read as presses. The protocol facts match
OpenBikeControl's BikeControl (`zwift_clickv2`, `zwift_ride`, `constants`). No code was copied:
that project is under a non-commercial licence.
