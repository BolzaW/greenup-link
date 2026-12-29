# `greenup-simulator`

A clean-room, high-fidelity virtual **ATmega2560 power-board simulator** for Legrand Green'Up Premium EV charging stations.

It allows developers and CI pipelines to run, debug, and test **Green'Up Link** end-to-end without requiring physical 230V/400V charging hardware.

---

## Purpose

`greenup-simulator` serves two main workflows:

1. **Interactive local development (CLI + virtual PTY serial ports)**: creates virtual `/tmp/ttyUSB*` serial devices backed by Unix pseudo-terminals so `greenup-link` can connect to one or two simulated charge points while you plug, charge, modulate current, or inject hardware faults live from a terminal REPL.
2. **Deterministic automated testing (Library API)**: exposes both a pure in-memory state machine (`AtmegaEngine`) and an async PTY worker (`AtmegaWorker` + `PtyPair::new_anonymous()`) used by `greenup-link`'s parallel End-to-End (E2E) integration test suites.

---

## Simulated Features

- **Hardware models & topologies**: single-phase and three-phase commercial references (e.g. `058001`, `058002`, `058011`, `058013`, `058042`), 20 A / 32 A ratings, DIP switch current step tables (`DIP1`–`DIP4` / `CCS`), single-point and dual-point (`Side 1` + `Side 2`) configurations.
- **State machines & electrical physics**:
  - Type 2S (`State:A`, `B`, `C`, `D`, `E`, `W` 6.1 s deceleration delay, `L`, `Y` sleep, `X` software reset) and Domestic Schuko (`State:F`, `G`, `H`) cycles, including T2S preemption over Schuko.
  - Multi-layer current setpoint arbitration (`CCS`, `CCCa` PP cable resistor limit, `CC`, `CCEl`, `CCTIC`), contactor switching, realistic current ramp-up/down, voltage/frequency, and Wh/kWh energy accumulation.
  - Operating modes `FM:1` (Direct), `FM:2` (`FM2` Off-Peak / On-Off dry-contact conditioning & `DOK`/`DNOK` derogation), and `FM:4` (`PAOK`/`PANOK` external supervisor pause/resume).
  - Hardware fault injection & recovery (`E:xxxx`), local front stop button (`SB` / `SBF`), and watchdog / communication timeout behavior.
- **Selectable firmware profiles**:
  - **Stock `V01.19.02` (default)**: faithful stock UART protocol quirks, IEC 61851-1 PWM lower clamp (`7 A` single-phase / `13 A` three-phase), Linky TIC auto-detection (`1200` Historic / `9600` Standard in `State:A`), and Peak-Hour (HP) shedding.
  - **Custom `V00.11.91` (`--fw-profile v00.11.91` / `.with_custom_firmware(true)`)**: `About?` identification, configurable `TICMode:0..4` (`disabled`, `normal`, `shed_only`, `hc_hp_only`, `telemetry_only`), rich `TICInfo?` telemetry, `6.0 A` PWM floor (single- and three-phase), `0.1 A` decimal current modulation (e.g. `CC:7.3`), and 5-digit `UpdateAuth:` verification.
  - **Custom `V00.11.92` (`--custom-fw` / `--fw-profile v00.11.92` / `.with_firmware_profile(FirmwareProfile::CustomV00_11_92)`)**: all `V00.11.91` features plus ATmega EEPROM lifetime counters (`SessionCount?`, `TotalEnergy?`, pre-seedable via `--eeprom-sessions` / `--eeprom-energy-wh`) and 30 s TIC signal-loss expiration (`TICInfo:AUCUN` while preserving `frame_seen`).

---

## Usage

### 1. Interactive CLI Mode (Linux / WSL / Unix)

Start a single-point station (defaults to model `058013` on `/tmp/ttyUSB0` with stock firmware `V01.19.02`):

```bash
cargo run -p greenup-simulator
```

Customize the commercial reference, firmware profile, dual-point mode, or symlink paths:

```bash
# Single-phase 32A station with TIC and custom firmware V00.11.92 (with pre-seeded EEPROM counters)
cargo run -p greenup-simulator -- --model 058001 --custom-fw --eeprom-sessions 810 --eeprom-energy-wh 450000

# Explicitly test backward-compatibility with custom firmware V00.11.91
cargo run -p greenup-simulator -- --model 058001 --fw-profile v00.11.91

# Dual-point station (Point 1 on /tmp/ttyUSB0, Point 2 on /tmp/ttyUSB1)
cargo run -p greenup-simulator -- --model 058011 --dual \
  --port1 /tmp/ttyUSB0 --port2 /tmp/ttyUSB1
```

Point `greenup-link` to `/tmp/ttyUSB0` (and `/tmp/ttyUSB1` in dual mode), then drive the station from the `greenup-sim>` prompt:

| Command | Description |
| :--- | :--- |
| `status` | Display live hardware dashboard (state, CP/PP, contactor, current, energy, FM, errors) |
| `plug [side]` | Connect EV cable (`State:B`, `CP = 9V`) |
| `charge [side]` | Vehicle requests power (`State:C` / `State:E`, contactor closes, current ramps up) |
| `pause [side]` | Vehicle suspends charge (`State:B`, contactor opens) |
| `resume [side]` | Vehicle resumes charge |
| `unplug [side]` | Disconnect EV cable (`State:L` -> `State:A`, `CP = 12V`) |
| `car-limit [side] <amps>` | Change the vehicle onboard charger maximum current draw (e.g. `car-limit 1 13`) |
| `fault [side] [code]` | Inject a hardware fault code (e.g. `fault 1 E:0002`, defaults to `E:0010`) |
| `clear-fault [side]` | Clear active hardware fault |
| `scenario <full\|evcc> [side]` | Run an automated charging or dynamic modulation sequence |
| `help` / `quit` | Print command help or exit cleanly and remove PTY symlinks |

*(Note: `[side]` defaults to `1`; pass `2` when running with `--dual`.)*

### 2. Programmatic Usage in Rust Tests

For parallel integration tests without `/tmp` symlink collisions, allocate an anonymous PTY pair and spawn an `AtmegaWorker`:

```rust,no_run
use greenup_simulator::engine::EngineConfig;
use greenup_simulator::pty::PtyPair;
use greenup_simulator::worker::{AtmegaWorker, UserEvent};

# async fn demo() -> std::io::Result<()> {
let pty = PtyPair::new_anonymous()?;
let serial_path = pty.slave_path.to_string_lossy().into_owned();

let cfg = EngineConfig::for_reference("058001", 1).with_custom_firmware(true);
let (worker, _handle) = AtmegaWorker::spawn(pty, cfg)?;

// Pass `serial_path` to `greenup_driver::spawn_port(...)`, then trigger events:
let _ = worker.trigger(UserEvent::Plug).await;
let _ = worker.trigger(UserEvent::Charge).await;
# Ok(())
# }
```

In addition to CLI commands, `UserEvent` also supports programmatic injection of specific cable PP ratings (`PlugCable`), Schuko presence (`DomPlug`), dry-contact states (`DryContacts`), mains loss (`Mains`), and live Linky TIC datasets (`TicGrid`).

---

## Scope & Known Limitations (What Is Not Covered)

`greenup-simulator` accurately models the **ATmega2560 serial protocol and power-stage state machine** exposed to the Raspberry Pi Communication Kit, but intentionally does **not** emulate external peripheral buses or third-party subsystems:

- **`FM:6` (OCPP Mode) & `FM:5` (External / Modbus RTU Mode)**:
  - At the ATmega UART register level, `FM:5` and `FM:6` *are* accepted: switching to `FM:6` disables TIC, BLE, and `ModbusDLMA`, clears default socket authorizations so charging awaits explicit supervisor commands (`CAOK` / `CANOK`), reports `FM:6` and `OCPPPS?` (`OCPPStatus:...`), and stores `OCPPPACOK` / `OCPPPACNOK` / `OCPPCTO:<ms>`.
  - However, **no OCPP stack or RS-485 Modbus bus is simulated**: there is no OCPP Central System / WebSocket client, no `OCPPCTO` connection-timeout enforcement or Plug-and-Charge (`OCPPPAC`) transaction workflow, no physical/virtual RS-485 Modbus RTU traffic, no external MID energy meter polling (`ModbusEMA`), and no dynamic load management master (`ModbusDLMA`).
- **`FM:4` Autonomous RTC Weekly Schedules**:
  - `FM:4` authorization gating via `PAOK` / `PANOK` is simulated at the UART level, **but** autonomous internal RTC weekly calendar / time-slot evaluation is not simulated (and `greenup-link` itself uses `FM2` / `D` and resets `FM:4` back to `FM:1` when `force_fm1 = true`).
- **Bluetooth Low Energy (BLE) & Physical RFID Reader**:
  - Serial commands (`BTOK` / `BTNOK` / `BLETM:`, `RFIDE*`, `RFIDUM*`, `RFIDA:`, `RFIDId:`) update internal flags and return expected UART responses, **but** there is no simulated BLE GATT peripheral, mobile app pairing, or interactive RFID badge reader workflow in the CLI.
- **AVR Bootloader & Firmware Flashing**:
  - `UpdateAuth:` validates the CRC16-Modbus code (stock `V01.19.02`) or 5-digit unlock code (custom `V00.11.91`) and replies with `UpdateCodeOK` / `UpdateCodeNOK`, **but** does not jump into an AVR bootloader or accept firmware binary uploads.
- **Non-Unix Virtual Serial Ports**:
  - Virtual serial device creation (`PtyPair`) relies on POSIX pseudo-terminals (`openpty` / `ptsname_r`) and is only available on **Linux, WSL, and Unix/macOS**. Pure in-memory `AtmegaEngine` tests remain cross-platform.
