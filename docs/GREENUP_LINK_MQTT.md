# Green'up Link MQTT Integration & Home Assistant Auto-Discovery

Green'up Link features a built-in, fully autonomous **MQTT 3.1.1 client** designed to integrate your Legrand Green'up charging station with smart home platforms like **Home Assistant**, **EVCC**, **Node-RED**, and **Jeedom**.

---

## 1. Key Features

- **Autonomous Client**: Connects directly to your local MQTT broker (Mosquitto, Home Assistant MQTT add-on, etc.).
- **Unified Authentication**: Uses the existing `http.api_token` as the MQTT password (with optional configurable `username`).
- **Atomic Unitary Topics (`Report-by-Exception`)**: Every electrical, state, and control metric is published on its own dedicated topic as a raw scalar value (e.g. `greenup/connector/1/meter/active_power_w` -> `7360.0`). Topics are updated instantly on state changes and fully refreshed every 60 seconds with `retain: true`.
- **Home Assistant MQTT Auto-Discovery**: Automatically exposes the charging station and all active connectors to Home Assistant as a clean device with sensors, switches, numbers, and binary sensors. Zero manual YAML configuration required in Home Assistant!
- **Remote Control Topics (`.../set`)**: Enable/disable charging, suspend/authorize (`CAU`), simulate Start/Stop button (`SB`), toggle sockets (`T2C`/`2PC`), unlock, sleep, adjust current setpoints (`CC:XX`, RAM-only), and inject external grid voltage via MQTT.
- **Hardware Protection & Safety**:
  - Respects **Sniffer Mode**: all TX control commands are rejected if passive monitoring is enabled.
  - EEPROM Wear Protection: dynamic current modulation uses volatile `CC:XX` in RAM (zero EEPROM writes), while `CCEl` is kept aligned with the station's `CCS` baseline so it never silently caps charging or triggers EEPROM rewrites on reboot.
  - Range validation on current (7–32A, or 13–32A in three-phase on stock firmware; 6.0–32.0A with 0.1A resolution on custom firmware) and voltage (100–300V).
- **Isolated Custom Firmware Support (`[station] custom_firmware = true`)**: When enabled and a `V00.X.X` custom firmware is detected, optional `operating_mode` and dynamic Linky TIC telemetry topics (`.../grid/tic/<key>`) + Home Assistant Auto-Discovery entities are exposed. When `custom_firmware = false` (default) or on stock `V01.X.X` boards, **zero** custom topics or entities are emitted.

---

## 2. Configuration (`greenup.toml`)

MQTT is configured in the `[mqtt]` section of your `greenup.toml`:

```toml
[http]
bind = "0.0.0.0:8080"
# When set, this token also secures your MQTT client connection!
api_token = "my_secure_token_123"
kiosk_mode = false

[mqtt]
# Enable or disable the MQTT client:
# - false : (Default) MQTT client is not started.
# - true  : Green'up Link connects to the MQTT broker, publishes telemetry, and listens for commands.
enabled = true

# MQTT broker host and port (e.g. Mosquitto / Home Assistant broker).
# Default: "127.0.0.1:1883"
broker = "192.168.1.100:1883"

# Optional MQTT credentials.
# If password is omitted, it falls back to http.api_token (when set).
# Leave both empty for anonymous connection if your broker requires no credentials.
username = "homeassistant"
password = ""

# Base MQTT topic prefix.
# Default: "greenup"
base_topic = "greenup"

# Publish Home Assistant MQTT Auto-Discovery payloads (`homeassistant/.../config`).
# Default: true
ha_discovery = true
```

---

## 3. MQTT Topic Reference

All published telemetry topics have `retain: true` enabled.

### 3.1 Availability & LWT (Last Will and Testament)

| Topic | Values | Retain | Description |
| :--- | :--- | :--- | :--- |
| `<base>/availability` | `online` / `offline` | Yes | Service availability status. Automatically set to `offline` by broker if connection drops. |

### 3.2 Station Topics (`<base>/station/...`)

| Topic | Example Value | Description |
| :--- | :--- | :--- |
| `<base>/station/vendor` | `Legrand` | Manufacturer name |
| `<base>/station/model` | `059001` | Legrand commercial reference |
| `<base>/station/serial_number` | `059001A12345` | Unique serial number |
| `<base>/station/firmware_version` | `1.19.02` | ATmega mainboard firmware version |
| `<base>/station/hardware_version` | `V01.00` | ATmega hardware revision |
| `<base>/station/link_version` | `0.5.0` | Green'up Link daemon version |
| `<base>/station/production_date` | `2024-05-01` | Station production date *(when reported)* |
| `<base>/station/bluetooth_enabled` | `true` / `false` | Station Bluetooth status *(when reported)* |
| `<base>/station/mac_address` | `00:04:74:XX:XX:XX` | Legrand MAC address |
| `<base>/station/board_code` | `2` | Detected board code *(when reported)* |
| `<base>/station/custom_firmware_active` | `true` / `false` | Custom ATmega firmware active flag |
| `<base>/station/custom_firmware_about` | `GreenUp Custom FW 0.1.2` | Custom firmware banner *(when reported)* |
| `<base>/station/capabilities/phases` | `1` or `3` | Station AC phase count |
| `<base>/station/capabilities/max_power_kw` | `22.0` | Station maximum rated power (kW) |
| `<base>/station/capabilities/min_current_amps` | `7` / `13` / `6` | Minimum supported current (A) |
| `<base>/station/capabilities/max_current_amps` | `32` | Maximum supported current (A) |
| `<base>/station/capabilities/has_schuko` | `false` / `true` | Auxiliary domestic socket present |
| `<base>/station/capabilities/charging_points` | `1` or `2` | Number of physical charging points |
| `<base>/station/capabilities/is_known` | `true` / `false` | Reference recognized in hardware table |
| `<base>/station/capabilities/has_tic` | `true` / `false` | Linky TIC capability flag |
| `<base>/station/is_dual` | `false` / `true` | Dual charge point station indicator |
| `<base>/station/available_connectors` | `1` or `1,2` | Active charge point IDs |
| `<base>/station/serial/status` | `usb_connected` | USB link state (`usb_connected`, `usb_disconnected`, etc.) |
| `<base>/station/serial/port` | `/dev/ttyUSB0` | Active serial device path |
| `<base>/station/serial/sniffer_mode` | `false` / `true` | Sniffer mode (passive monitoring) state |
| `<base>/station/serial/message` | `Connected` | Human-readable serial connection message |
| `<base>/station/serial/last_rx_secs_ago` | `1` | Seconds elapsed since last received serial frame *(when available)* |
| `<base>/station/total_active_power_w` | `7360.0` | Total active power across all active connectors (W) |
| `<base>/station/voltage_v` | `232.4` | Effective grid voltage (V) |
| `<base>/station/voltage_source` | `default` / `external` | Voltage source (`default` = 230V, `external` = injected) |
| `<base>/station/voltage_ttl_remaining_s` | `42` | Remaining TTL in seconds for external voltage *(when active)* |
| `<base>/station/update/status` | `up_to_date` | Update status (`unknown`, `up_to_date`, `minor_available`, `major_available`) |
| `<base>/station/update/available` | `false` / `true` | Boolean flag indicating whether a newer release is available |
| `<base>/station/update/latest_version` | `1.2.0` | Latest published version on GitHub (defaults to current version if unreachable) |
| `<base>/station/update/release_url` | `https://github.com/...` | Direct URL to the latest GitHub release page |

---

### 3.3 Charge Point Topics (`<base>/connector/<id>/...`)

> `<id>` is `1` for the right / default charge point, and `2` for the left charge point on dual-socket stations.

#### Status & State (`.../status/...`)

| Topic | Example Value | Description |
| :--- | :--- | :--- |
| `<base>/connector/<id>/status/state` | `A`, `B`, `C`, `E`, `F` | IEC 61851-1 operating state |
| `<base>/connector/<id>/status/ocpp_status` | `Charging`, `Available`, ... | Standard OCPP 1.6-J ChargePointStatus |
| `<base>/connector/<id>/status/raw_code` | `D`, `A`, `B`, `J`, ... | Raw Legrand internal state machine letter |
| `<base>/connector/<id>/status/active_socket` | `none`, `t2s`, `domestic` | Active physical socket (`t2s`, `domestic`, or `none`) |
| `<base>/connector/<id>/status/vehicle_connected` | `true` / `false` | Vehicle plugged into the socket |
| `<base>/connector/<id>/status/charging` | `true` / `false` | Active power delivery in progress |
| `<base>/connector/<id>/status/session_stopped` | `true` / `false` | Session stopped via Stop button / `SBNOK` (`State:M` or `State:P`) |
| `<base>/connector/<id>/status/charge_complete` | `true` / `false` | Battery full / charging ended by EV |
| `<base>/connector/<id>/status/local_override` | `true` / `false` | Forced charge triggered locally via the station's physical button (`EM:XX1`) |
| `<base>/connector/<id>/status/error_code` | `0000` | ATmega hardware fault code |
| `<base>/connector/<id>/status/error_description` | `` / `...` | Human-readable fault description (empty string when cleared) |

#### Electrical Metering (`.../meter/...`)

| Topic | Unit | Example Value | Description |
| :--- | :--- | :--- | :--- |
| `<base>/connector/<id>/meter/active_power_w` | W | `7360.0` | Real-time charging active power |
| `<base>/connector/<id>/meter/energy_total_kwh` | kWh | `12.345` | Current session energy delivered (kept for backwards compatibility) |
| `<base>/connector/<id>/meter/energy_total_wh` | Wh | `12345.0` | Current session energy delivered in Wh (kept for backwards compatibility) |
| `<base>/connector/<id>/meter/lifetime_energy_kwh` | kWh | `987.654` | Cumulative lifetime energy persisted across sessions/restarts (monotonically synced from ATmega EEPROM at startup on `V00.11.92+` when `auto_sync_eeprom_energy = true`) |
| `<base>/connector/<id>/meter/lifetime_energy_wh` | Wh | `987654.0` | Cumulative lifetime energy in Wh persisted across sessions/restarts |
| `<base>/connector/<id>/meter/lifetime_sessions` *(Custom FW V00.11.92+ only)* | sessions | `810` | Cumulative charging session count read from ATmega2560 EEPROM (`SessionCount?`) |
| `<base>/connector/<id>/meter/voltage_v` | V | `231.8` | Real-time aggregate voltage (`L1` on 1-phase, average on 3-phase) |
| `<base>/connector/<id>/meter/voltage_l1_v` | V | `231.2` | Phase L1 voltage |
| `<base>/connector/<id>/meter/voltage_l2_v` | V | `229.8` | Phase L2 voltage (`0.0` on single-phase stations) |
| `<base>/connector/<id>/meter/voltage_l3_v` | V | `232.1` | Phase L3 voltage (`0.0` on single-phase stations) |
| `<base>/connector/<id>/meter/voltage_source` | - | `default` / `tic` / `external` | Active voltage source (`external > tic > default`) |
| `<base>/connector/<id>/meter/voltage_ttl_remaining_s` | s | `42` | Remaining TTL in seconds for external voltage *(when active)* |
| `<base>/connector/<id>/meter/current_amps` | A | `31.85` | Real-time aggregate/L1 current delivered to the EV |
| `<base>/connector/<id>/meter/current_l1_amps` | A | `16.10` | Phase L1 current |
| `<base>/connector/<id>/meter/current_l2_amps` | A | `15.90` | Phase L2 current (`0.00` on single-phase stations) |
| `<base>/connector/<id>/meter/current_l3_amps` | A | `16.00` | Phase L3 current (`0.00` on single-phase stations) |
| `<base>/connector/<id>/meter/frequency_hz` | Hz | `50.0` | Grid frequency |

#### Charging Control & Consignes (`.../control/...`)

| Topic | Unit | Example Value | Description |
| :--- | :--- | :--- | :--- |
| `<base>/connector/<id>/control/charge` | - | `ON` / `OFF` | Master charge authorization switch state |
| `<base>/connector/<id>/control/setpoint_amps` | A | `16` | Current setpoint configured (`CC`) |
| `<base>/connector/<id>/control/setpoint_amps_f` *(Custom FW only)* | A | `8.7` | 0.1 A floating-point current setpoint (`CC`) |
| `<base>/connector/<id>/control/applied_limit_amps` | A | `16` | Effective current limit currently applied by the station (`CC`) |
| `<base>/connector/<id>/control/min_allowed_amps` | A | `7` | Minimum allowed current (`7` / `13` in Stock; `6` in Custom FW) |
| `<base>/connector/<id>/control/max_hardware_amps` | A | `32` | Maximum hardware capacity of the station |
| `<base>/connector/<id>/control/local_override` | - | `true` / `false` | Local physical button override active |
| `<base>/connector/<id>/control/pilot_voltage_v` | V | `6` | Control Pilot (CP) voltage *(when reported)* |

#### Linky TIC Grid Status (`.../grid/...`)

| Topic | Example Value | Description |
| :--- | :--- | :--- |
| `<base>/connector/<id>/grid/tic_connected` | `true` / `false` | Linky TIC module connected |
| `<base>/connector/<id>/grid/tic_mode` | `standard`, `historic`, `none` | TIC baud rate mode (9600, 1200, none) |
| `<base>/connector/<id>/grid/tic_baud_rate` | `9600` | Detected TIC baud rate in bps *(when connected)* |
| `<base>/connector/<id>/grid/operating_mode` *(Custom FW only)* | `telemetry_only` | Active TIC operating mode (`disabled`, `normal`, `shed_only`, `hc_hp_only`, `telemetry_only`) |
| `<base>/connector/<id>/grid/tic/mode` *(Custom FW only)* | `standard` | Frame mode reported by `TICInfo?` (`aucun`, `historique`, `standard`) |
| `<base>/connector/<id>/grid/tic/<key>` *(Custom FW only)* | `227`, `HEURE PLEINE` | Dynamic Linky TIC register values in lowercase (only present keys are published, e.g. `urms1`, `irms1`, `sinsts`, `east`, `ltarf`, `papp`, `base`, `ptec`). When TIC transitions to `TICInfo:AUCUN` (e.g. after 30 s signal loss on `V00.11.92+`), previously published retained field topics are automatically purged with an empty payload. |

#### Charging Session History (`.../session/...`)

| Topic | Unit | Example Value | Description |
| :--- | :--- | :--- | :--- |
| `<base>/connector/<id>/session/active` | - | `true` / `false` | Active session currently in progress |
| `<base>/connector/<id>/session/duration_seconds` | s | `3742` | Total duration connected |
| `<base>/connector/<id>/session/energy_wh` | Wh | `14250.0` | Total energy delivered during this session |

---

## 4. Remote Control Command Topics (`.../set`)

Publishing to these topics allows external systems to pilot the charging station.

### 4.1 Centralized Charge & Actuator Control

**Topic**: `<base>/connector/<id>/control/charge/set`

| Payload | ATmega Command(s) | Behavior |
| :--- | :--- | :--- |
| `enable`, `ON`, `1`, `true` | `FM2:0` + `DOK` *(+ `T2COK`/`2PCOK`/`CAUOK` if blocked)* | Universal adaptive supervisor enable (clears any blocking gate) |
| `disable`, `OFF`, `0`, `false` | `DNOK` + `FM2:1` *(+ `T2FNOK`/`2PFNOK` if forced)* | Universal adaptive supervisor disable (`State:W` $\rightarrow$ `State:B`, respects `local_override` lock) |
| `standalone` *(alias `autonomous`)* | Conditional (`FM2:0`, `DNOK`, `T2FNOK`, `2PFNOK`, `T2COK`, `2PCOK`, `CAUOK`, `SBOK`, `SNOK`, `PANOK`, `PAFCNOK`, `Dec:0`, `RFIDENOK`, `ModbusEMA:0`, `ModbusDLMA:0`, `FM:1`) | Restores native standalone / direct charging by conditionally clearing only active locks and overrides without modifying `CC` |
| `authorize` | `CAUOK` | Restores charge authorization (`CAU:1`) *(rejected if TIC is active)* |
| `suspend` | `CAUNOK` | Cleanly suspends charge (`State:W` $\rightarrow$ `State:B`/`J`/`F`), keeps cable locked & session open *(rejected if TIC is active)* |
| `start_session` | `SBOK` | Simulates Start button press (exits `State:M`/`P`, re-locks T2S, opens new session, `status/session_stopped` = `false`) |
| `stop_session` | `SBNOK` | Simulates Stop button press (`State:W`, closes session `WT/CT`, unlocks T2S, parks in `State:M`/`P`, `status/session_stopped` = `true`) |
| `enable_type2` / `disable_type2` | `T2COK` / `T2CNOK` | Enables or disables the Type 2 socket (aborts/unlocks T2S and freezes detection in `State:A`) |
| `enable_domestic` / `disable_domestic` | `2PCOK` / `2PCNOK` | Enables or disables the auxiliary domestic Schuko (2P+T) socket |
| `force_type2` / `unforce_type2` | `T2FOK` / `T2FNOK` | Forces or unforces immediate Type 2 charging (bypasses schedules, `CAU`, `FM2`) |
| `force_domestic` / `unforce_domestic` | `2PFOK` / `2PFNOK` | Forces or unforces immediate domestic Schuko charging |
| `enable_derogation` / `disable_derogation` | `DOK` / `DNOK` | Toggles off-peak / schedule derogation without modifying `FM2` |
| `unlock` | `Unlock` | Cleanly stops charge (`State:W`), closes session, and unlocks Type 2 cable |
| `sleep` / `wake` | `SOK` / `SNOK` | Enters (`State:Y`, OCPP `Unavailable`) or exits (`State:A`) persistent deep sleep |

### 4.2 Current Limit Setpoint

**Topic**: `<base>/connector/<id>/control/setpoint_amps/set`

- **Payload**:
  - **Stock Firmware**: numeric string between `7` and `32` (`13`–`32` in three-phase). Decimal numbers are automatically rounded to the nearest integer (`CC:XX`).
  - **Custom Firmware (`custom_firmware = true` + `V00.X.X`)**: numeric string between `6.0` and `32.0` (both single and three-phase) with `0.1 A` resolution (`CC:XX.X`).
- **Behavior**:
  - Sends `CC` (volatile supervisor register in RAM) so frequent solar/load-balancing updates never wear out the ATmega2560 EEPROM (~100,000-cycle limit on `CCEl:XX`).
  - In active charging states (`C`, `D`, `E`, `I`), the ATmega immediately applies `min(CCS, CCCa, CCEl, CC, CCTIC)` to the PWM; outside those states, the value takes effect as soon as charging starts.

### 4.3 Linky TIC Control *(Custom Firmware only)*

These topics are ignored unless `[station] custom_firmware = true` and a `V00.X.X` firmware is active:

- **Set TIC Operating Mode**: `<base>/connector/<id>/grid/operating_mode/set`
  - **Payload**: `0..4` or `disabled`, `normal`, `shed_only`, `hc_hp_only`, `telemetry_only` (sends `TICMode:X`).
- **Pull TIC Telemetry**: `<base>/connector/<id>/grid/tic/pull/set`
  - **Payload**: any non-empty payload (e.g. `1`) — triggers an immediate `TICInfo?` query and republishes `<base>/connector/<id>/grid/tic/...`.

### 4.4 External Grid Voltage Injection (Single- & Three-Phase)

Allows injecting live voltage measured by an external device (e.g. Enedis Linky TIC, Shelly 3EM, solar inverter) into Green'up Link to obtain exact per-phase power and energy calculations ($P = U_1 I_1 + U_2 I_2 + U_3 I_3$).

**Global Topics**:
- `<base>/station/voltage/set` (scalar, `{"voltage": ...}`, `{"voltages": [v1, v2, v3]}`, or `{"voltage_l1": ...}`)
- `<base>/station/voltage_l1/set`, `<base>/station/voltage_l2/set`, `<base>/station/voltage_l3/set`

**Per-Point Topics**:
- `<base>/connector/<id>/meter/voltage_v/set`
- `<base>/connector/<id>/meter/voltage_l1_v/set`, `<base>/connector/<id>/meter/voltage_l2_v/set`, `<base>/connector/<id>/meter/voltage_l3_v/set`

- **Simple Payload**: floating point string between `100.0` and `300.0` (e.g. `236.4`). Automatically applies a 60-second TTL.
- **JSON Payloads with Custom TTL**:
  ```json
  {"voltage": 236.4, "ttl_seconds": 120}
  ```
  ```json
  {"voltages": [231.2, 229.8, 232.1], "ttl_seconds": 60}
  ```
  ```json
  {"voltage_l2": 229.8, "ttl_seconds": 60}
  ```
- **Priority & Fallback**: Per phase independently, `"external"` takes priority over `"tic"` (fresh Linky TIC `URMS1..3` when `[station] auto_voltage_from_tic = true`, TTL `max(60s, 3 × tic_pull_interval_secs)`, remapped via `[station] tic_phase_order`, default `[1, 2, 3]`), which takes priority over `"default"` (`230.0 V`).

### 4.5 Lifetime Energy Restoration / Calibration

Allows restoring or initializing the cumulative lifetime energy counter without manually editing `lifetime_energy.json` (useful for Raspberry Pi migrations, reinstalls, or OverlayFS setups where disk persistence is disabled with `max_sessions = 0`).

- **Topics**:
  - `<base>/connector/<id>/meter/lifetime_energy_kwh/set`
  - `<base>/connector/<id>/meter/lifetime_energy_wh/set`
- **Scalar Payload** (`force = false`, safe against stale retained messages):
  - Numeric string between `0` and `10000000` (kWh) or `10000000000` (Wh), e.g. `142.85` or `142850.0`.
- **JSON Payload (optional `force: true` to allow decreases or resets to `0`)**:
  ```json
  {"energy_kwh": 142.85, "force": true}
  ```
  ```json
  {"energy_wh": 50000.0, "force": true}
  ```
  *(A generic `"value"` key is also accepted instead of `"energy_kwh"`/`"energy_wh"`, provided the other unit key is absent.)*
- **Safety Guarantees**:
  - Decreases are **ignored** (logged as `WARN`) unless `force: true` is explicitly passed in JSON.
  - Never publish with `retain: true` on these `.../set` topics.
  - Allowed in Sniffer mode and while USB is disconnected (no serial TX).
  - Intentionally **not** exposed as an editable Home Assistant `number` entity to prevent accidental clicks from corrupting Energy Dashboard history.

---

## 5. Home Assistant Auto-Discovery

When `ha_discovery = true` is enabled in `greenup.toml`, Green'up Link automatically registers the charging station in Home Assistant via the standard MQTT Discovery mechanism.

### Discovered Device & Entities

The device is automatically grouped under **Settings > Devices & Services > MQTT**:

- **Device Name**: `Legrand Green'up (<model>)`
- **Manufacturer**: `Legrand`
- **Firmware Version**: `<link_version> (FW <firmware_version>)`

#### Exposed Entities per Connector:

1. **Sensors**:
   - `Power` (W, device_class: `power`, state_class: `measurement`)
   - `Total Energy` (kWh, session energy, device_class: `energy`, state_class: `total_increasing`)
   - `Lifetime Energy` (kWh, cumulative persisted energy, device_class: `energy`, state_class: `total_increasing`)
   - `Current` (A, device_class: `current`, state_class: `measurement`)
   - `Current L1` / `Current L2` / `Current L3` (A, per-phase currents, device_class: `current`, state_class: `measurement`)
   - `Voltage` (V, device_class: `voltage`, state_class: `measurement`)
   - `Voltage L1` / `Voltage L2` / `Voltage L3` *(three-phase stations only, read-only sensors)* (V, device_class: `voltage`, state_class: `measurement`)
   - `IEC State` (State A, B, C, E, F)
   - `OCPP Status` (Available, Preparing, Charging, Faulted...)
   - `Applied Limit` (A, effective current applied by ATmega)
2. **Binary Sensors**:
   - `Vehicle Connected` (device_class: `plug`)
   - `Charging` (device_class: `battery_charging`)
   - `Session Active` (icon: `mdi:progress-clock`)
   - `Local Override` (physical button forced charge active)
3. **Controls (Switches & Numbers)**:
   - `Charge` Switch (`ON` / `OFF`)
   - `Current Setpoint` Number Slider (`7A–32A` / `13A–32A` step `1A` in Stock; `6A–32A` step `0.1A` in Custom FW)
4. **Custom Firmware Entities *(only when `custom_firmware = true` + `V00.X.X`)* **:
   - `Lifetime Sessions` Sensor *(V00.11.92+ only, `state_class: total_increasing`)*
   - `TIC Operating Mode` Select (`disabled`, `normal`, `shed_only`, `hc_hp_only`, `telemetry_only`)
   - `TIC Pull` Button (triggers `TICInfo?`)
   - `TIC Frame Mode` Sensor (`aucun`, `historique`, `standard`)
   - Dynamic TIC Register Sensors (created automatically for every present register: `URMS1..3` in `V`, `IRMS1..3`/`IINST*`/`ISOUSC`/`ADPS` in `A`, `SINST*`/`PAPP` in `VA`, `PREF` in `kVA`, `EAST`/`EAIT`/`EASF*`/`BASE`/`HCHC`/`HCHP` in `Wh`, plus text registers like `LTARF`, `STGE`, `PTEC`, `DEMAIN`, `NTARF`). Each TIC register sensor uses `availability_mode: "all"` on `<base>/availability` and `<base>/connector/<id>/grid/tic_connected`, so it cleanly becomes `Unavailable` upon TIC signal loss (`TICInfo:AUCUN`) without deleting the entity or losing HA statistics.
5. **Station Level Controls**:
   - `Station Total Power` (W)
   - `Grid Voltage Injection` Number (100V – 300V, step 0.5V)
   - `Station Sniffer Mode` Binary Sensor
   - `Green'Up Link Update` Update Entity (`homeassistant/update/...`, diagnostic, native HA update banner & release link)
   - `Station Update Status` Sensor (`homeassistant/sensor/...`, diagnostic: `unknown`, `up_to_date`, `minor_available`, `major_available`)

> 📖 **Full Home Assistant Setup Guide:**  
> For step-by-step instructions on verifying the discovered device in the UI, configuring the Energy Dashboard, and setting up automated grid voltage injection:  
> 👉 **[Home Assistant Integration Guide](HOME_ASSISTANT_INTEGRATION.md)**

---

## 6. EVCC Integration

EVCC can control and monitor Legrand Green'up charging stations natively through Green'up Link using either MQTT (recommended for sub-second reactive load balancing) or the HTTP REST API.

For complete EVCC configuration guides, YAML examples, dual charge point setups, and off-peak rate scheduling:
👉 **[EVCC Integration Guide](EVCC_INTEGRATION.md#4-mqtt-based-integration-recommended)**

---

## 7. Home Assistant Integration

Green'up Link automatically exposes all station sensors, switches, numbers, and binary sensors to Home Assistant using native MQTT Auto-Discovery.

For the comprehensive Home Assistant documentation — including UI-based entity inspection, Energy Dashboard setup, and step-by-step UI automation guides for real-time grid voltage synchronization:
👉 **[Home Assistant Integration Guide](HOME_ASSISTANT_INTEGRATION.md)**
