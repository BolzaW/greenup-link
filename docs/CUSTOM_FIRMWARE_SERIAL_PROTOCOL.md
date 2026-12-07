# Custom Firmware Serial Protocol — Annex to Legrand Serial Protocol

> **Scope:** Extensions implemented by custom ATmega2560 firmwares (`V00.X.X`, e.g. `V00.11.90` patched from official `V01.19.02`).  
> **Stock Reference:** For all native Legrand commands and spontaneous frames, see **[Legrand Serial Protocol](LEGRAND_SERIAL_PROTOCOL.md)**.  
> **Safety & Isolation:** In Green'Up Link, custom-firmware support is **disabled by default** (`[station] custom_firmware = false` in `greenup.toml`). Even when enabled (`custom_firmware = true`), `greenup-driver` physically blocks all custom commands unless the board reports a `V00.X.X` software version.

---

## 1. Firmware Identification & Activation (`V00.X.X`)

Custom firmwares use a `V00.X.X` version numbering scheme (below official `V01.X.X` releases) so that:
1. Green'Up Link can cleanly distinguish custom boards from official Legrand boards via `SoftwareVersion?`.
2. Official Legrand flashing tools will still accept overwriting a custom firmware with an official `V01.X.X` image without anti-downgrade rejection.

| Feature | Stock Firmware (`V01.X.X`) | Custom Firmware (`V00.X.X`) |
| :--- | :--- | :--- |
| `About?` | Rejected (`Default:About?`) | Returns firmware patch banner |
| `TICMode?` / `TICMode:X` | Rejected (`Default:TICMode...`) | Controls Linky TIC operating mode (`0..4`) |
| `TICInfo?` | Rejected (`Default:TICInfo?`) | Returns aggregated Linky TIC telemetry frame |
| `CC:<val>` resolution | Integer Amperes only (`CC:16`) | Integer or 0.1 A decimal (`CC:08.7`, `CC:25.6`, `CC:06`) |
| Minimum PWM current floor | `7 A` (1-phase) / `13 A` (3-phase) | **`6.0 A`** (both 1-phase and 3-phase, 16-bit Timer3 PWM) |
| `UpdateAuth:<code>` | Strict board-derived 5-digit code | Accepts any 5-digit code (or official board code) |

---

## 2. Custom Serial Commands (TX / RX)

All commands follow the same physical UART framing (`115200 bps, 8N1`, TX terminated by `\r`, RX terminated by `\r\n`).

| Command (TX) | Expected Reply (RX) | Description |
| :--- | :--- | :--- |
| `About?` | `About:<banner>` | Returns custom firmware identification, base official version, author, and project URL (e.g. `About:Custom FW patch V00.11.90 (based on official V01.19.02) \| Author: BolzaW \| ...`). |
| `TICMode?` | `TICMode:<0..4>` | Queries the active Linky TIC operating mode. |
| `TICMode:<0..4>` | `TICMode:<0..4>` or `TICMode:NOK` | Sets the Linky TIC operating mode. Returns `TICMode:NOK` if the mode digit is outside `0..4`. |
| `TICInfo?` | `TICInfo:<mode>[;KEY:VAL...]` | Returns the latest parsed Linky TIC registers in a single semicolon-delimited frame. |
| `CC:<XX.X>` | `CC:<XX>` or `CC:<XX.X>` | Sets the volatile RAM supervisor current limit with `0.1 A` resolution (`6.0` to `32.0 A`). Both `.` and `,` decimal separators are accepted by the ATmega. Integer values (e.g. `6.0`) are echoed as `CC:06`. |

---

## 3. Linky TIC Operating Modes (`TICMode:<0..4>`)

| Code | Name | Dynamic Shedding | HC/HP Tariff Control | Telemetry (`TICInfo?`) |
| :---: | :--- | :---: | :---: | :---: |
| `0` | `disabled` | Off | Off (forced authorized) | Off (`TICInfo:AUCUN`) |
| `1` | `normal` *(default)* | On | On | On |
| `2` | `shed_only` | On | Off (forced authorized) | On |
| `3` | `hc_hp_only` | Off (`63 A`) | On | On |
| `4` | `telemetry_only` | Off (`63 A`) | Off (forced authorized) | On (domotics read-only) |

---

## 4. Aggregated TIC Telemetry Frame (`TICInfo?`)

`TICInfo?` returns a single line starting with `TICInfo:` followed by the detected Linky TIC mode and only the registers actually received from the meter:

- **No TIC signal / disabled**:
  ```text
  TICInfo:AUCUN
  ```
- **Standard TIC (9600 bps, single-phase example)**:
  ```text
  TICInfo:STANDARD;URMS1:227;IRMS1:2;PREF:6;SINSTS:520;EAST:52776847;EASF01:43446777;EASF02:6989763;NTARF:2;STGE:003AC401;LTARF:HEURE PLEINE
  ```
- **Historique TIC (1200 bps, three-phase example)**:
  ```text
  TICInfo:HISTORIQUE;IINST:2;IINST2:3;IINST3:1;ISOUSC:30;PAPP:1380;BASE:1234567;PTEC:HP..
  ```

### Supported Registers

| Mode | Register Key | Unit / Format | Description |
| :--- | :--- | :--- | :--- |
| Standard | `URMS1`, `URMS2`, `URMS3` | `V` (int) | RMS voltage per phase |
| Standard | `IRMS1`, `IRMS2`, `IRMS3` | `A` (int) | RMS current per phase |
| Standard | `PREF` | `kVA` (int) | Reference / subscribed power |
| Standard | `SINSTS` *(mono)* / `SINSTS1..3` *(tri)* | `VA` (int) | Instantaneous apparent power drawn |
| Standard | `SINSTI` | `VA` (int) | Instantaneous apparent power injected (solar) |
| Standard | `EAST` | `Wh` (int) | Total active energy imported |
| Standard | `EAIT` | `Wh` (int) | Total active energy exported |
| Standard | `EASF01`, `EASF02` | `Wh` (int) | Supplier tariff index 1 & 2 |
| Standard | `NTARF` | int (`1..10`) | Active tariff index |
| Standard | `STGE` | hex string | Linky status register (8 hex chars) |
| Standard | `LTARF` | text | Active tariff label (e.g. `HEURE PLEINE`) |
| Historique | `IINST`, `IINST2`, `IINST3` | `A` (int) | Instantaneous current per phase |
| Historique | `ISOUSC` | `A` (int) | Subscribed current |
| Historique | `PAPP` | `VA` (int) | Apparent power |
| Historique | `BASE`, `HCHC`, `HCHP` | `Wh` (int) | Base / Off-Peak / Peak energy counters |
| Historique | `ADPS` | `A` (int) | Subscribed power exceedance alert |
| Historique | `DEMAIN` | text | Tomorrow tariff color (Tempo) |
| Historique | `PTEC` | text | Active tariff period (e.g. `HP..`, `HC..`) |
