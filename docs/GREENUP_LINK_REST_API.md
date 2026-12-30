# Green'Up Link - REST API Documentation

This API allows interfacing the Green'Up Link software with any standard home automation controller (Home Assistant, Jeedom, Node-RED, etc.). All responses are in JSON format.

## 🔒 Authentication (Optional)

By default, `api_token` is empty (`""`) in `greenup.toml` (open access on trusted local networks).
If you configure a non-empty `api_token` in `/opt/greenup-link/greenup.toml` (or via the `GREENUP_API_TOKEN` environment variable), all `/api/*` endpoints require authentication by default (`kiosk_mode = false`).
If `kiosk_mode = true` is configured under `[http]`, the Web IHM and read-only `GET` endpoints are accessible without a token, while all write/action endpoints (`POST`, `DELETE`) and `/api/logs/export` remain protected by `api_token`.

Three standard authentication methods are supported simultaneously against the same `api_token`:

1. **Bearer Token (Recommended for EVCC, Home Assistant, scripts)**:
   ```http
   Authorization: Bearer <your_api_token>
   ```
2. **API Key Header**:
   ```http
   X-API-Key: <your_api_token>
   ```
3. **HTTP Basic Auth** (with any username or empty username, and `<your_api_token>` as password):
   ```bash
   curl -u :your_api_token http://<station_ip>:8080/api/status
   ```

*(Note: For browser Server-Sent Events `/api/logs/stream` and file downloads `/api/logs/export`, passing `?token=<your_api_token>` in the query string is also supported).*

---

## 📋 Endpoints Overview

### Canonical & Standard Endpoints (Recommended for EVCC, HA, OCPP)
| Method | Endpoint | Description |
| :--- | :--- | :--- |
| `GET` | `/api/state` | Full canonical station snapshot (Station metadata + Connectors status/meter/control/grid) |
| `GET` | `/api/station` | Station static identity & capabilities (aligned with OCPP `BootNotification`) |
| `GET` | `/api/connectors` | List of all connectors / EVSEs with status, control, meter, grid |
| `GET` | `/api/connectors/:id` | Connector details by index (`1` or `2`) |
| `GET` | `/api/connectors/:id/status` | Connector status (IEC 61851 & OCPP 1.6-J ChargePointStatus) |
| `GET` | `/api/connectors/:id/meter` | Connector electrical metering (Power, Energy, Voltage, Current, Frequency) |
| `GET` | `/api/status` | Real-time status for primary/queried side (`iec`, `ocpp`, `connected`, `charging`) |
| `GET` | `/api/meter` | Real-time electrical metering for primary/queried side (`power_w`, `energy_kwh`, etc.) |

### Control & Actions
| Method | Endpoint | Description |
| :--- | :--- | :--- |
| `POST` | `/api/charge` | Control charge state, authorization, sockets, overrides, unlock, and sleep (`enable`, `disable`, `authorize`, `suspend`, `start_session`, `stop_session`, etc.) |
| `POST` | `/api/current/:amps` | Current limit (`CC:XX`, RAM-only; `7A–32A` / `13A–32A` 3P in Stock, `6.0A–32.0A` 0.1A step in Custom FW) |
| `POST` | `/api/voltage` | Inject external grid voltage (`{"voltage": 230.0}`) |
| `POST` | `/api/init` | Relaunch startup sequence |
| `POST` | `/api/reset` | ATmega board hardware restart (`Reset`) |
| `POST` | `/api/tic/refresh` | Stock: TIC speed detection (`TICTM:1`, `State:A` only). Custom FW: pulls `TICInfo?` in any state |
| `GET` | `/api/tic/info` | **[Custom FW only]** Read high-level Linky TIC telemetry & operating mode (`403` in Stock) |
| `POST` | `/api/tic/info` | **[Custom FW only]** Trigger an immediate `TICInfo?` pull (`403` in Stock) |
| `POST` | `/api/tic/mode` | **[Custom FW only]** Set Linky TIC operating mode `0..4` (`TICMode:X`, `403` in Stock) |
| `POST` | `/api/update/check` | Manually check GitHub for a newer Green'Up Link release (30s cooldown) |
| `POST` | `/api/bluetooth` | Enable / disable Bluetooth |
| `POST` | `/api/command` | Raw serial command (debug, strictly guarded) |

### Charging Session Management
| Method | Endpoint | Description |
| :--- | :--- | :--- |
| `GET` | `/api/sessions` | List saved charging sessions and get real-time active session summary |
| `GET` | `/api/sessions/:id/export` | Export session 1-second timeseries telemetry (`format=csv\|txt\|zip`) |
| `DELETE` | `/api/sessions/:id` | Permanently delete a finished session from disk |

### Logs & Diagnostics
| Method | Endpoint | Description |
| :--- | :--- | :--- |
| `GET` | `/api/logs` | Recent in-memory logs (last 500 entries) |
| `GET` | `/api/logs/stream` | Real-time Server-Sent Events (SSE) log stream |
| `GET` | `/api/logs/export` | Download the current daily log file (`.log`) |
| `GET` | `/api/logs/level` | Get currently active log level |
| `POST` | `/api/logs/level` | Update active log level dynamically at runtime |

### System & Low-Level Diagnostics
| Method | Endpoint | Description |
| :--- | :--- | :--- |
| `GET` | `/api/driver/raw` | Raw serial cache snapshot (DIP switches, internal registers, TIC raw) |
| `GET` | `/api/auth/status` | Check authentication requirement, token validity, and kiosk mode |

---

## 📡 Read Endpoints (GET)

### 1. Get canonical station snapshot (OCPP 1.6-J & EVCC structured)
- **URL**: `/api/state`
- **Method**: `GET`
- **Query Parameter**: `side` (optional, `1` or `2`)
- **Description**: Returns the unified, clean hierarchical data model for the entire charging station, including station-level metadata and an array of individual connectors (`EVSEs`). Designed as the canonical backbone for OCPP 1.6-J, EVCC, and Home Assistant.
- **Typical Response**:
  ```json
  {
    "station": {
      "vendor": "Legrand",
      "model": "058001",
      "serial_number": "012345",
      "hardware_version": "V02.01.01",
      "firmware_version": "V01.18.10",
      "link_version": "1.1.0-dev",
      "production_date": "21W20",
      "is_dual": false,
      "available_connectors": [1],
      "board_code": "13862",
      "capabilities": {
        "phases": 1,
        "max_power_kw": 7.4,
        "min_current_amps": 7,
        "max_current_amps": 32,
        "has_schuko": false,
        "charging_points": 1,
        "is_known": true,
        "has_tic": true
      },
      "serial_connection": {
        "status": "usb_connected",
        "port": "/dev/ttyUSB0",
        "sniffer_mode": false,
        "message": "USB serial link active - Station connected",
        "last_rx_secs_ago": 0
      },
      "update": {
        "status": "up_to_date",
        "update_available": false,
        "current_version": "1.1.0-dev",
        "latest_version": "1.0.0",
        "release_url": "https://github.com/BolzaW/greenup-link/releases/tag/v1.0.0",
        "published_at": "2026-11-18T12:00:00Z",
        "last_checked": "2026-11-19T16:15:00+01:00"
      }
    },
    "connectors": [
      {
        "id": 1,
        "status": {
          "ocpp": "Charging",
          "iec": "C",
          "raw_code": "C",
          "active_socket": "t2s",
          "vehicle_connected": true,
          "charging": true,
          "session_stopped": false,
          "charge_complete": false,
          "local_override": false,
          "error_code": "0000"
        },
        "control": {
          "setpoint_amps": 16,
          "applied_limit_amps": 16,
          "min_allowed_amps": 7,
          "max_hardware_amps": 32,
          "charge_authorized": true,
          "local_override": false
        },
        "meter": {
          "power_w": 3680.0,
          "energy_kwh": 14.52,
          "energy_total_wh": 14520.0,
          "lifetime_energy_kwh": 142.85,
          "lifetime_energy_wh": 142850.0,
          "current_a": 16.0,
          "currents_a": [16.0, 0.0, 0.0],
          "voltage_v": 230.0,
          "voltage_source": "default",
          "frequency_hz": 50.0
        },
        "grid": {
          "tic_connected": true,
          "tic_mode": "standard",
          "tic_baud_rate": 9600
        }
      }
    ]
  }
  ```

---

### 2. Get station identity & capabilities
- **URL**: `/api/station`
- **Method**: `GET`
- **Description**: Returns static identity information, capabilities, and serial port health. Ideal for discovery or OCPP `BootNotification` payloads.
- **Typical Response**:
  ```json
  {
    "vendor": "Legrand",
    "model": "058001",
    "serial_number": "012345",
    "hardware_version": "V02.01.01",
    "firmware_version": "V01.18.10",
    "link_version": "1.1.0-dev",
    "production_date": "21W20",
    "is_dual": false,
    "available_connectors": [1],
    "board_code": "13862",
    "capabilities": {
      "phases": 1,
      "max_power_kw": 7.4,
      "min_current_amps": 7,
      "max_current_amps": 32,
      "has_schuko": false,
      "charging_points": 1,
      "is_known": true,
      "has_tic": true
    },
    "serial_connection": {
      "status": "usb_connected",
      "port": "/dev/ttyUSB0",
      "sniffer_mode": false,
      "message": "USB serial link active - Station connected",
      "last_rx_secs_ago": 0
    },
    "update": {
      "status": "up_to_date",
      "update_available": false,
      "current_version": "1.1.0-dev",
      "latest_version": "1.0.0",
      "release_url": "https://github.com/BolzaW/greenup-link/releases/tag/v1.0.0",
      "published_at": "2026-11-18T12:00:00Z",
      "last_checked": "2026-11-19T16:15:00+01:00"
    }
  }
  ```

---

### 3. Get connector list & specific connector data
- **URLs**:
  - `/api/connectors` (all connectors)
  - `/api/connectors/:id` (specific connector: `1` or `2`)
- **Method**: `GET`
- **Description**: Returns dynamic state, control parameters, metering, and grid telemetry for each socket.
- **Typical Response (`GET /api/connectors/1`)**:
  ```json
  {
    "id": 1,
    "status": {
      "ocpp": "Charging",
      "iec": "C",
      "raw_code": "C",
      "active_socket": "t2s",
      "vehicle_connected": true,
      "charging": true,
      "session_stopped": false,
      "charge_complete": false,
      "local_override": false,
      "error_code": "0000"
    },
    "control": {
      "setpoint_amps": 16,
      "applied_limit_amps": 16,
      "min_allowed_amps": 7,
      "max_hardware_amps": 32,
      "charge_authorized": true,
      "local_override": false
    },
    "meter": {
      "power_w": 3680.0,
      "energy_kwh": 14.52,
      "energy_total_wh": 14520.0,
      "lifetime_energy_kwh": 142.85,
      "lifetime_energy_wh": 142850.0,
      "current_a": 16.0,
      "currents_a": [16.0, 0.0, 0.0],
      "voltage_v": 230.0,
      "voltage_source": "default",
      "frequency_hz": 50.0
    },
    "grid": {
      "tic_connected": true,
      "tic_mode": "standard",
      "tic_baud_rate": 9600
    }
  }
  ```

---

### 4. Fast Status & Metering Endpoints (Optimized for EVCC & Home Assistant)
- **URLs**:
  - `/api/status` (flat status for primary socket or `?side=1|2`)
  - `/api/meter` (flat metering for primary socket or `?side=1|2`)
  - `/api/connectors/:id/status` (flat status for specific connector)
  - `/api/connectors/:id/meter` (flat metering for specific connector)
- **Method**: `GET`
- **Description**: Ultra-compact, high-speed JSON endpoints designed specifically for EVCC and Home Assistant polling loops (minimal JSON serialization overhead).
- **`GET /api/status` Response**:
  ```json
  {
    "iec": "C",
    "ocpp": "Charging",
    "connected": true,
    "charging": true,
    "error_code": "0000",
    "error_description": "No error"
  }
  ```
- **`GET /api/meter` Response**:
  ```json
  {
    "power_w": 3680.0,
    "energy_kwh": 14.52,
    "energy_total_wh": 14520.0,
    "lifetime_energy_kwh": 142.85,
    "lifetime_energy_wh": 142850.0,
    "lifetime_sessions": 810,
    "current_a": 16.0,
    "currents_a": [16.0, 0.0, 0.0],
    "voltage_v": 230.0,
    "voltage_source": "default",
    "frequency_hz": 50.0
  }
  ```

---

### 5. Raw Driver Cache Snapshot
- **URL**: `/api/driver/raw`
- **Method**: `GET`
- **Query Parameter**: `side` (optional, `1` or `2`)
- **Description**: Returns the low-level cached snapshot directly extracted from raw serial frames exchanged with the ATmega2560 board. Useful for deep hardware diagnostics, inspecting DIP switch positions, or checking internal raw register values. On custom firmware `V00.11.92+` (with `custom_firmware = true`), `atmega.custom` also includes raw `session_count` and `total_energy_wh` EEPROM values.
- **Note on `meter.lifetime_sessions`**: Present on `/api/status`, `/api/connector`, and `/api/meter` **only** when running custom firmware `V00.11.92+` (`custom_firmware = true`); omitted completely on stock firmware and older custom versions (`V00.11.90` / `V00.11.91`).
- **Typical Response (Single Charge Point)**:
  ```json
  {
    "reference": "058001",
    "serial_number": "012345",
    "software_version": "V01.17.78",
    "hardware_version": "V02.01.01",
    "week_year_production": "21W20",
    "side": 1,
    "side_raw": "49",
    "state": "A",
    "cc": 16,
    "cci": 0.0,
    "dip1": "0",
    "dip2": "0",
    "dip3": "0",
    "dip4": "0",
    "t2c": "1",
    "t2f": "0",
    "fm": "2",
    "fm2": "1",
    "d": "0",
    "dec": "0",
    "sb": "1",
    "dom": "0",
    "fcs": "0",
    "bt": "0",
    "initialized": true,
    "tic_mode": "STANDARD",
    "urms1": "233",
    "irms1": "0",
    "pref": "0"
  }
  ```
  *(On dual-socket stations without `?side`, returns `{ "dual_mode": true, "point1": {...}, "point2": {...} }`).*

---

### 6. Check Authentication Status
- **URL**: `/api/auth/status`
- **Method**: `GET`
- **Description**: Public endpoint allowing client applications and the Web UI to check whether authentication is active, whether the provided token (in header or query string) is valid, and if Kiosk Mode is enabled.
- **Typical Response (Authentication Required & Valid Token)**:
  ```json
  {
    "auth_required": true,
    "authenticated": true,
    "kiosk_mode": false
  }
  ```
- **Typical Response (Authentication Disabled / Open Access)**:
  ```json
  {
    "auth_required": false,
    "authenticated": true,
    "kiosk_mode": false
  }
  ```

---

## 🛠️ Action Endpoints (POST)

> [!IMPORTANT]
> **USB Connection Guard:** If the USB serial link with the station is not active (`serial.status != "usb_connected"`), all POST action endpoints immediately return HTTP `503 Service Unavailable` with a descriptive message:
> ```json
> {
>   "status": "error",
>   "error": "Command unavailable: USB cable disconnected (no USB adapter detected)",
>   "serial_status": "usb_disconnected"
> }
> ```

### 7. Control charge state
- **URL**: `/api/charge`
- **Method**: `POST`
- **Query Parameter**: `side` (optional, `1` or `2`)
- **Body (JSON)**:
  ```json
  { "action": "enable" }
  ```

#### Supported actions and exact hardware behavior:

##### 7.1 Universal Adaptive Supervisor Control (`FM2` + `D`) — *Recommended for EMS / EVCC / Home Assistant*
- **`enable`** (`FM2:0` + `DOK` + adaptive unblock): Clears external dry-contact conditioning (`FM2:0`) and activates derogation (`DOK`). Automatically adds `T2COK` if Type 2 was disabled (`T2C:0`), `2PCOK` if domestic was disabled (`2PC:0`), and `CAUOK` if `CAU:0` while TIC is inactive. Overrides physical Linky TIC Peak Hours (HP) while keeping autonomous TIC load-shedding (`CCTIC`) active.
- **`disable`** (`DNOK` + `FM2:1` + adaptive unforce): Clears derogation (`DNOK`) and asserts Contact 1 conditioning (`FM2:1`), ramping down via `State:W` and holding the vehicle locked in `State:B`. Automatically adds `T2FNOK` / `2PFNOK` if a forced override was active. If `local_override` (physical front-button long press) is active within the `local_override_disable_lock_secs` window, returns HTTP `200 OK` with `{ "status": "ignored", "reason": "local_override_active", "local_override": true, "lock_remaining_secs": ... }`.
- **`standalone`** *(alias `autonomous`)*: Returns the station to native standalone / direct charging behavior without altering the `CC` current limit. Conditionally emits only the commands needed to clear active locks or overrides: `FM2:0` (if `FM2 != 0`), `DNOK` (if `D != 0` or `local_override`), `T2FNOK` / `2PFNOK` (if forced), `T2COK` / `2PCOK` (if disabled), `CAUOK` (if `CAU == 0` and TIC inactive), `SBOK` (if stopped in `State:M`/`P`), `SNOK` (if sleeping in `State:Y`), `PANOK` / `PAFCNOK` (if planning flags set), `Dec:0` (if deferred timer active), `RFIDENOK` (if `RFIDE == 1` or trapped in `State:K`/`O`), `ModbusEMA:0` / `ModbusDLMA:0` (if external Modbus meter/DLM enabled), and `FM:1` (only if trapped in `FM:4`/`5`/`6` or to re-arm Linky TIC MUX after `ModbusEMA:0`, preserving `CC`). Mapped to the Web UI **Autonome / Standalone** button.

##### 7.2 Clean Charge Suspension & Authorization (`CAU`) — *Session & Lock Preserved*
- **`suspend`** (`CAUNOK`): Cleanly suspends charging (`State:W` $\le 6.1\text{ s}$ $\rightarrow$ `State:B` / `State:J` / `State:F`) without closing the ATmega session or unlocking the Type 2 cable. Blocks charging even if a physical Off-Peak dry contact (pin 27) or `DOK` is active.
- **`authorize`** (`CAUOK`): Restores charge authorization (`CAU:1`), allowing `State:B` $\rightarrow$ `State:C` or `State:J` $\rightarrow$ `State:I`.

##### 7.3 Front Panel Start/Stop Button Simulation (`SB`) — *Closes Session & Unlocks Cable*
- **`stop_session`** (`SBNOK`): Simulates a short press ($< 1\text{ s}$) on the physical Stop button. Ramps down via `State:W`, **closes the ATmega internal session** (emits `WT/CT` ticket and writes EEPROM history), **unlocks the Type 2 cable**, and parks in `State:M` (or `State:P` for domestic, setting `status.session_stopped = true`).
- **`start_session`** (`SBOK`): Simulates a short press on the physical Start button. Exits `State:M`/`State:P` via `State:A`, re-locks the Type 2 cable, and opens a new session in `State:B` (`status.session_stopped = false`).

##### 7.4 Hardware Socket Availability (`T2C` / `2PC`)
- **`enable_type2`** (`T2COK`): Enables the Type 2 socket (`T2C:1`).
- **`disable_type2`** (`T2CNOK`): Disables the Type 2 socket (`T2C:0`). Aborts and unlocks any active Type 2 session and freezes Type 2 detection in `State:A` (the domestic socket remains operational).
- **`enable_domestic`** (`2PCOK`): Enables the auxiliary domestic (Schuko / 2P+T) socket (`2PC:1`).
- **`disable_domestic`** (`2PCNOK`): Disables the auxiliary domestic (Schuko / 2P+T) socket (`2PC:0`). Aborts any active domestic session and ignores domestic plug insertion.

##### 7.5 Priority Forced Overrides (`T2F` / `2PF`)
- **`force_type2`** (`T2FOK`): Forces immediate charging on the Type 2 socket, bypassing schedules, `FM2`, `CAU`, and `Dec` timers.
- **`unforce_type2`** (`T2FNOK`): Releases the forced Type 2 override.
- **`force_domestic`** (`2PFOK`): Forces immediate charging on the domestic (Schuko) socket, bypassing schedules, `FM2`, `CAU`, and `Dec` timers.
- **`unforce_domestic`** (`2PFNOK`): Releases the forced domestic override.

##### 7.6 Off-Peak Derogation (`D`), Cable Unlock & Deep Sleep (`S`)
- **`enable_derogation`** (`DOK`): Activates off-peak / schedule derogation (`D:1`) for the current session without modifying `FM2`.
- **`disable_derogation`** (`DNOK`): Deactivates off-peak / schedule derogation (`D:0`) without modifying `FM2`.
- **`unlock`** (`Unlock`): Cleanly stops any active charge (`State:W`), closes the session, fires the Type 2 motorized unlock pulse, and transitions to `State:A`.
- **`sleep`** (`SOK`): Cleanly stops any active charge (`State:W`), unlocks the Type 2 cable, turns off LEDs, and puts the station into persistent deep sleep (`State:Y`, OCPP `Unavailable`).
- **`wake`** (`SNOK`): Wakes the station from deep sleep (`State:Y` $\rightarrow$ `State:A`).

> [!NOTE]
> Legacy `"pause"` and `"resume"` actions have been removed; use `"suspend"` / `"authorize"` for clean in-session pause/resume (cable locked) or `"stop_session"` / `"start_session"` to simulate the physical front Stop/Start button (session closed & cable unlocked). Note that `CAU` (`"suspend"` / `"authorize"`) is **not compatible** with a connected and active TIC interface and is rejected with `400 Bad Request` (`"not supported while TIC active"`).

- **Typical Response**:
  ```json
  { "status": "success" }
  ```

---

### 8. Modify current limit
- **URL**: `/api/current/:amps`
- **Method**: `POST`
- **Query Parameter**: `side` (optional, `1` or `2`)
- **URL Parameter**: `:amps` (numeric, integer or decimal).
  - **Stock Firmware**: `7` to `32` A in single-phase (`13` to `32` A in three-phase); decimal numbers such as `16.7` are automatically rounded to the nearest integer (`CC:17`).
  - **Custom Firmware (`custom_firmware = true` + `V00.X.X`)**: `6.0` to `32.0` A (both single-phase and three-phase) with `0.1 A` resolution (`CC:08.7`, `CC:25.6`).
- **Description**: Sets the current limit target via `CC` (volatile supervisor register in RAM). In active charging states (`C`, `D`, `E`, `I`), the ATmega immediately recalculates the Control Pilot PWM using `min(CCS, CCCa, CCEl, CC, CCTIC)`.
- **Security & EEPROM Protection**: The API rejects any value outside the active floor/ceiling (`[7, 32]` / `[13, 32]` in stock, `[6.0, 32.0]` in custom) with a `400` error. Using `CC` instead of `CCEl:XX` is a deliberate hardware-protection choice: `CCEl:XX` writes to EEPROM on every value change, which would wear out the ATmega2560's ~100,000-cycle EEPROM under frequent solar modulation (e.g. EVCC). `CC` is 100% RAM-based (zero EEPROM wear) while preserving all ATmega safeguards (`CCCa`, `CCTIC`, `CCS`), and `greenup-link` separately ensures `CCEl` stays aligned with the station's `CCS` baseline.
- **Typical Response**:
  - Stock: `{ "status": "success", "message": "Current limit set to 16A" }`
  - Custom FW: `{ "status": "success", "message": "Current limit set to 8.7A", "amps": 9, "amps_f": 8.7 }`

---

### 9. Inject external grid voltage (single- or three-phase)
- **URL**: `/api/voltage`
- **Method**: `POST`
- **Body (JSON)**:
  - **Scalar (backward compatible — applies to all phases)**:
    ```json
    { "voltage": 234.5, "ttl_seconds": 60 }
    ```
  - **Three-phase array**:
    ```json
    { "voltages": [231.2, 229.8, 232.1], "ttl_seconds": 60 }
    ```
  - **Partial per-phase update (unspecified phases remain untouched)**:
    ```json
    { "voltage_l1": 231.2, "voltage_l2": 229.8, "ttl_seconds": 60 }
    ```
  *(Note: `ttl_seconds` is optional and defaults to `60`. Setting `ttl_seconds: 0` clears the targeted external override(s) — or all phases when no voltage field is provided — falling back to fresh Linky TIC `URMS1..3` if enabled, otherwise nominal `230.0 V`.)*
- **Description & Source Priority**: Injects measured grid voltage(s) from an external meter (Shelly 3EM, Home Assistant, etc.) globally across all charge points. Green'Up Link computes active power per phase ($P = U_1 I_1 + U_2 I_2 + U_3 I_3$). Per-phase source priority is strictly deterministic:
  1. `"external"` (REST `POST /api/voltage` or MQTT `.../set`) while fresh
  2. `"tic"` (Linky TIC `URMS1..3` when `[station] auto_voltage_from_tic = true` and fresh, TTL = `max(60s, 3 × tic_pull_interval_secs)`, remapped via `[station] tic_phase_order`, default `[1, 2, 3]` — e.g. `[2]` for a single-phase station wired on house L2 or `[2, 3, 1]` for rotated three-phase wiring)
  3. `"default"` (`230.0 V`, or `0.0 V` if USB disconnected)
  *(If `"external"` and `"tic"` are both fresh on the same active phase and diverge by `> 15 V`, a throttled `WARN` log is emitted.)*
- **Validation**: Accepts finite values between `100.0` and `300.0` V. Rejects mixing `voltage` with `voltages`/`voltage_l1..3`. Allowed even in Sniffer mode (`sniffer_mode = true`).
- **Typical Response**:
  ```json
  {
    "status": "success",
    "voltage": 231.0,
    "voltages": [231.2, 229.8, 232.1],
    "source": "external",
    "ttl_seconds": 60
  }
  ```

---

### 9b. Set or restore cumulative lifetime energy
- **URL**: `/api/meter/lifetime-energy`
- **Method**: `POST`
- **Query Parameter**: `side` (optional: `1` or `2`, defaults to `1`; returns `404` if `side=2` on a single-point station, `400` if outside `{1, 2}`)
- **Body (JSON)**: Provide **either** `energy_kwh` **or** `energy_wh` (mutually exclusive), plus optional `force` (defaults to `false`):
  ```json
  { "energy_kwh": 142.85 }
  ```
  ```json
  { "energy_wh": 142850.0, "force": true }
  ```
- **Description**: Sets or restores the cumulative lifetime energy counter in RAM and persists it atomically to `lifetime_energy.json` (useful after reinstalling, upgrading a Raspberry Pi, or running with OverlayFS / `max_sessions = 0`). Purely software-side (no serial TX): allowed in Sniffer mode and while USB is disconnected, while remaining protected by `api_token` (disallowed in Kiosk read-only mode).
- **Validation & Safety**:
  - Accepts finite values between `0` and `10 000 000 kWh` (`10 000 000 000 Wh`).
  - **Monotonic guard**: decreases are rejected with **`409 Conflict`** unless `force: true` is explicitly passed, protecting Home Assistant / EVCC `total_increasing` meters from accidental spikes.
- **Typical Response (`200 OK`)**:
  ```json
  {
    "status": "success",
    "side": 1,
    "previous_energy_kwh": 0.0,
    "lifetime_energy_kwh": 142.85,
    "lifetime_energy_wh": 142850.0,
    "persisted": true
  }
  ```
  *(Note: `persisted` is `false` when disk recording is disabled via `max_sessions = 0`, while the RAM counter is still updated.)*
- **Error Responses**:
  - `400 Bad Request`: missing/both units, invalid `side`, or out-of-range value.
  - `404 Not Found`: `side=2` requested on a single-point station.
  - `409 Conflict`: requested value is lower than current value without `force: true` (includes `current_energy_kwh`).

---

### 10. Relaunch initialization sequence
- **URL**: `/api/init`
- **Method**: `POST`
- **Query Parameter**: `side` (optional, `1` or `2`)
- **Description**: Replays the startup sequence: `RaspberryPiModeOK`, then querying information (`SoftwareVersion?`, `HardwareVersion?`, `SerialNumber?`, `Reference?`, `WeekYearProduction?`) and states (`State?`, `FM?`, `CC?`, `CCEl?`, `CP?`, `T2C?`, `SB?`, `E?`, `BT?`). The response is immediate, the sequence runs in the background.
- **Note**: After initialization, post-init checks automatically run `TICTM:1` (on stock firmware in `State:A` when `has_tic` is true) or `About?` / `TICMode?` / `TICInfo?` (when `custom_firmware = true`, plus `SessionCount?` / `TotalEnergy?` on `V00.11.92+`). On `V00.11.92+`, if `[station] auto_sync_eeprom_energy = true` (default), `TotalEnergy?` performs a one-time monotonic upward sync into `lifetime_energy_wh` **at startup only** (never at end of session, preserving Green'Up Link's real-voltage trapezoidal integration). You can re-trigger TIC detection explicitly via `/api/tic/refresh`.
- **Typical Response**:
  ```json
  { "status": "success", "message": "Initialization sequence started" }
  ```

---

### 11. Restart power board
- **URL**: `/api/reset`
- **Method**: `POST`
- **Query Parameter**: `side` (optional, `1` or `2`)
- **Description**: Sends the `Reset` command to the ATmega board to force a hardware restart. Useful to unblock the station when it remains stuck in `State:A` while `T2C:1` and `CP:9` (vehicle plugged in): state `B` never arrives without a reset.
- **Typical Response**:
  ```json
  { "status": "success", "message": "ATmega board restart requested" }
  ```

---

### 12. Start TIC (Linky) detection / refresh
- **URL**: `/api/tic/refresh`
- **Method**: `POST`
- **Query Parameter**: `side` (optional, `1` or `2`)
- **Behavior**:
  - **Stock Firmware**: Starts customer tele-information (TIC) speed detection (`TICTM:1` -> `TICTestB:` -> `TICTM:0`). Only allowed when the station is idle (`State:A`); otherwise returns `400`:
    ```json
    { "error": "TIC detection can only be done when the station is free (State:A). Current state: M" }
    ```
  - **Custom Firmware (`custom_firmware = true` + `V00.X.X`)**: Sends `TICInfo?` directly (allowed in **any** state; `State:A` is not required), unless cached data is fresher than `[station] tic_pull_interval_secs` (default `10s`).
- **Typical Response (Success)**:
  - Stock: `{ "status": "success", "message": "TIC detection started" }`
  - Custom FW: `{ "status": "success", "message": "TICInfo? query sent" }` (or `{ "status": "success", "cached": true, "message": "TICInfo cache is fresh (< 10s)" }` when within the configured freshness window)

---

### 12a. Read or pull Linky TIC telemetry *(Custom Firmware only)*
- **URL**: `/api/tic/info`
- **Method**: `GET` (read cached model) or `POST` (trigger immediate `TICInfo?` query, honoring `[station] tic_pull_interval_secs` freshness cache)
- **Query Parameter**: `side` (optional, `1` or `2`)
- **Stock Guard**: Returns `403 Forbidden` if `[station] custom_firmware = false` or if the connected board is running an official Legrand firmware (`V01.X.X`).
- **Typical `GET` Response (`200 OK`)**:
  ```json
  {
    "operating_mode": "telemetry_only",
    "telemetry": {
      "mode": "standard",
      "fields": {
        "URMS1": 227,
        "IRMS1": 2,
        "PREF": 6,
        "SINSTS": 520,
        "EAST": 52776847,
        "LTARF": "HEURE PLEINE"
      }
    }
  }
  ```

---

### 12b-custom. Set Linky TIC operating mode *(Custom Firmware only)*
- **URL**: `/api/tic/mode`
- **Method**: `POST`
- **Query Parameter**: `side` (optional, `1` or `2`)
- **Body (JSON)**: Accepts numeric code (`0..4`) or string (`"disabled"`, `"normal"`, `"shed_only"`, `"hc_hp_only"`, `"telemetry_only"`):
  ```json
  { "mode": 4 }
  ```
- **Stock Guard**: Returns `403 Forbidden` if `[station] custom_firmware = false` or if the connected board is running an official Legrand firmware.
- **Typical Response (`200 OK`)**:
  ```json
  { "status": "success", "operating_mode": "telemetry_only", "code": 4 }
  ```

---

### 12b. Check for Software Updates
- **URL**: `/api/update/check`
- **Method**: `POST`
- **Description**: Manually queries the GitHub Releases API (`BolzaW/greenup-link`) to compare the running version against the latest published release. Green'Up Link **never downloads or installs binaries automatically**. Subject to a 30-second cooldown between manual requests (`429 Too Many Requests` if called too frequently).
- **Status Values (`station.update.status`)**:
  - `unknown`: GitHub unreachable, check disabled (`check_updates = false`), or not yet checked.
  - `up_to_date`: Running version is up to date (or ahead of the latest release).
  - `minor_available`: A newer minor or patch release is available (or final release for a `-dev` build).
  - `major_available`: A newer major release is available.
- **Typical Response (`200 OK`)**:
  ```json
  {
    "status": "checked",
    "update": {
      "status": "minor_available",
      "update_available": true,
      "current_version": "1.1.0",
      "latest_version": "1.2.0",
      "release_url": "https://github.com/BolzaW/greenup-link/releases/tag/v1.2.0",
      "published_at": "2026-11-19T14:00:00Z",
      "release_notes": "...",
      "last_checked": "2026-11-19T16:15:00+01:00"
    }
  }
  ```

---

### 13. Enable / Disable Bluetooth
- **URL**: `/api/bluetooth`
- **Method**: `POST`
- **Query Parameter**: `side` (optional, `1` or `2`)
- **Body (JSON)**:
  ```json
  { "enabled": true }
  ```
- **Description**: Turns the station's Bluetooth module on (`enabled: true`) or off (`enabled: false`) (`BTOK` / `BTNOK`). Useful to prevent the Legrand smartphone app from overriding home automation instructions.
- **Typical Response**:
  ```json
  { "status": "success", "message": "Bluetooth disabled successfully" }
  ```

---

### 14. Send raw command (Debug/Advanced)
- **URL**: `/api/command`
- **Method**: `POST`
- **Query Parameter**: `side` (optional, `1` or `2`)
- **Body (Plain text)**: the command to send (e.g., `State?`)
- **Description**: Directly transmits the string on the serial port. Reserved for testing and debugging. See [`LEGRAND_SERIAL_PROTOCOL.md`](LEGRAND_SERIAL_PROTOCOL.md) for the list of known commands. Carriage return (`\r\n`) line endings are managed automatically by the API and do not need to be added manually.
- **Validation & Security**:
  - Whitelist: only characters matching `[a-zA-Z0-9:?]` are accepted (strictly eliminates CRLF `\r`, `\n`, control characters, and injection attempts).
  - Length: maximum 20 characters (`1..=20`).
  - Blocked in Sniffer mode (`sniffer_mode = true` → `403 Forbidden`).
  - If invalid, returns HTTP `400 Bad Request`:
    ```json
    {
      "status": "error",
      "error": "Invalid command format. Allowed characters: [a-zA-Z0-9:?], length 1-20 characters."
    }
    ```
- **Typical Response**:
  ```json
  { "status": "success", "message": "Command sent" }
  ```

---

## 💾 Charging Session Management Endpoints

Green'Up Link includes an adaptive session recorder that logs timeseries telemetry (state, current, limit, voltage, power, energy) to disk for every charging session: `1` sample/second on state changes or current variations `> 0.8 A`, and `1` sample every `60` seconds in steady state.

### 15. List recorded charging sessions & active session
- **URL**: `/api/sessions`
- **Method**: `GET`
- **Query Parameter**: `side` (optional, `1` or `2`, defaults to `1`)
- **Description**: Returns all saved charging sessions stored on disk (sorted chronologically, newest first), along with a live summary of the currently active charging session (if a vehicle is plugged in). For multi-phase sessions (`"2-phase"` or `"3-phase"`), optional `max_currents_a` and `avg_currents_a` triplets (`[L1, L2, L3]`) are included, and `current_a` / `max_current_a` / `avg_current_a` report `max(L1, L2, L3)`.
- **Typical Response**:
  ```json
  {
    "active_session": {
      "session_id": "session_side1_2026-11-10_14-30-00",
      "side": 1,
      "start_time": "2026-11-10 14:30:00",
      "elapsed_seconds": 1250,
      "charging_duration_seconds": 1200,
      "total_energy_kwh": 3.42,
      "current_a": 31.1,
      "power_w": 7150.2,
      "max_current_a": 32.0,
      "avg_current_a": 31.1,
      "max_power_w": 7360.0,
      "avg_power_w": 7150.2,
      "state": "D",
      "iec_state": "C",
      "phase": "1-phase",
      "plug_type": "Type 2",
      "has_csv": true
    },
    "sessions": [
      {
        "id": "session_side1_2026-11-09_18-30-15",
        "side": 1,
        "start_time": "2026-11-09 18:30:15",
        "end_time": "2026-11-09 22:15:30",
        "termination_reason": "Session stopped (State: A > 60s)",
        "total_duration_seconds": 13515,
        "charging_duration_seconds": 13200,
        "idle_duration_seconds": 315,
        "total_energy_kwh": 26.4,
        "phase": "3-phase",
        "plug_type": "Type 2",
        "max_current_a": 32.0,
        "avg_current_a": 30.6,
        "max_currents_a": [32.0, 31.8, 31.9],
        "avg_currents_a": [30.6, 30.4, 30.5],
        "max_power_w": 22080.0,
        "avg_power_w": 21105.0,
        "has_csv": true,
        "has_txt": true,
        "csv_size_bytes": 18420
      }
    ]
  }
  ```

---

### 16. Export session data
- **URL**: `/api/sessions/:id/export`
- **Method**: `GET`
- **URL Parameter**: `:id` (e.g. `session_side1_2026-11-09_18-30-15`)
- **Query Parameter**: `format` (optional: `csv`, `txt`, or `zip`, defaults to `csv`)
- **Description**: Downloads detailed session telemetry recorded on disk:
  - `csv` (`text/csv`): Adaptive timeseries samples (`1 s` on changes / `60 s` steady-state), uniform 14-column schema across mono and three-phase stations (single-phase sessions write `0.00` / `0.0` for `L2`/`L3`; legacy 8-column CSVs remain fully supported on read/recovery):
    ```text
    timestamp,elapsed_s,state,current_a,limit_a,voltage_v,power_w,energy_kwh,current_l1_a,current_l2_a,current_l3_a,voltage_l1_v,voltage_l2_v,voltage_l3_v
    2026-11-09T18:30:15+01:00,0,B,0.00,16,234.2,0,0.000,0.00,0.00,0.00,234.2,0.0,0.0
    2026-11-09T18:30:16+01:00,1,D,15.80,16,233.8,3694,0.001,15.80,0.00,0.00,233.8,0.0,0.0
    ...
    ```
    *(For multi-phase sessions, `current_a` is `max(L1, L2, L3)` so it remains directly comparable to `limit_a`.)*
  - `txt` (`text/plain`): Legacy ticket summary format compatible with Legrand KitCom tickets.
  - `zip` (`application/zip`): Compressed archive containing both `.csv` and `.txt` files.
- **Header**: Returns `Content-Disposition: attachment; filename="<id>.<ext>"`.

---

### 17. Delete a recorded session
- **URL**: `/api/sessions/:id`
- **Method**: `DELETE`
- **URL Parameter**: `:id` (e.g. `20261109_183015`)
- **Description**: Permanently deletes the session's `.csv` and `.txt` files from disk.
- **Safety Guard**: Any attempt to delete the currently active session (`:id = active`) is rejected with HTTP `409 Conflict`.
- **Typical Response**:
  ```json
  {
    "message": "Session deleted successfully",
    "id": "20261109_183015"
  }
  ```

---

## 📋 Log Management Endpoints

### 18. Get recent in-memory logs
- **URL**: `/api/logs`
- **Method**: `GET`
- **Description**: Returns the ring buffer of the most recent 500 log entries recorded by the server since startup. Used by the Web UI console to populate the history on page load.
- **Typical Response**:
  ```json
  [
    {
      "id": 1,
      "timestamp": "00:15:20.123",
      "category": "SERIAL_RX",
      "side": 1,
      "level": "DEBUG",
      "message": "State:A"
    },
    {
      "id": 2,
      "timestamp": "00:15:21.050",
      "category": "API",
      "side": null,
      "level": "INFO",
      "message": "GET request /api/state"
    }
  ]
  ```

---

### 19. Stream real-time logs (SSE)
- **URL**: `/api/logs/stream`
- **Method**: `GET`
- **Content-Type**: `text/event-stream`
- **Description**: Server-Sent Events (SSE) stream broadcasting all newly generated log entries in real-time. Automatic keep-alive pings are transmitted to keep persistent connections alive. *(Authentication can be provided via `?token=<your_api_token>` query parameter in addition to standard headers)*.

---

### 20. Download daily log file
- **URL**: `/api/logs/export`
- **Method**: `GET`
- **Content-Type**: `text/plain; charset=utf-8`
- **Content-Disposition**: `attachment; filename="greenup_YYYY-MM-DD.log"`
- **Description**: Downloads the raw text content of the active daily log file on the server. *(Accepts `?token=<your_api_token>` query parameter)*.

---

### 21. Get active log level
- **URL**: `/api/logs/level`
- **Method**: `GET`
- **Description**: Returns the currently active logging threshold filter (applied equally to stdout console and disk files).
- **Typical Response**:
  ```json
  {
    "level": "INFO",
    "max_console_logs": 500
  }
  ```

---

### 22. Update active log level dynamically
- **URL**: `/api/logs/level`
- **Method**: `POST`
- **Body (JSON)**:
  ```json
  {
    "level": "DEBUG"
  }
  ```
  *(Supported levels: `"ERROR"`, `"WARN"`, `"INFO"`, `"DEBUG"`, `"TRACE"`)*
- **Description**: Dynamically updates the logging threshold filter at runtime without requiring a service or Raspberry Pi restart.
- **Typical Response**:
  ```json
  {
    "status": "success",
    "level": "DEBUG"
  }
  ```
