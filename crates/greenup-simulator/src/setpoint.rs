/// Inputs required to compute the consolidated current setpoint (`CC`) and CP PWM.
#[derive(Debug, Clone, Copy)]
pub struct SetpointInputs {
    pub ccs: u8,
    pub cc_ca: u8,
    pub cp_direct_request: bool,
    pub tic_enabled: bool,
    pub cc_tic: u8,
    pub kit_com: bool,
    pub cc_bles: u8,
    pub modbus_limit_flag: bool,
    pub cc_blesh: u8,
    pub cc_el: u8,
    pub cc_co: u8,
    pub is_single_phase: bool,
    pub single_phase_detected: bool,
}

/// Result of setpoint computation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SetpointResult {
    pub cc: u8,
    /// Tenths of an Ampere (`60` = `6.0 A`, `87` = `8.7 A`).
    pub cc_tenths: u16,
    /// Timer3 PWM register value (`0..=250` stock, or 16-bit scaled to `0..=255`).
    pub pwm_ocr: u8,
    /// Current advertised to the EV by the CP PWM duty cycle (Amps).
    pub pwm_advertised_amps: f32,
}

/// Computes the consolidated setpoint (`CC`) and Control Pilot PWM (`V01.19.02` stock rules).
pub fn compute_setpoint(inp: SetpointInputs) -> SetpointResult {
    let mut current = inp.ccs.min(inp.cc_ca);

    if inp.cp_direct_request && current > 16 {
        current = 16;
    }

    if inp.tic_enabled {
        current = current.min(inp.cc_tic);
    }

    if !inp.kit_com {
        current = current.min(inp.cc_bles);
        if inp.modbus_limit_flag {
            current = current.min(inp.cc_blesh);
        }
    } else {
        current = current.min(inp.cc_el.min(inp.cc_co));
    }

    // Stock IEC 61851-1 PWM calculation with hardware lower clamp
    // duty(%) = I / 0.6 ; scale 250 -> pwm = I / 0.6 * 250 / 100
    let mut pwm = ((current as f32) / 0.6 * 250.0 / 100.0) as u16;
    if pwm < 30 {
        pwm = 30;
    }
    if !inp.is_single_phase && !inp.single_phase_detected && pwm < 55 {
        pwm = 55;
    }
    if pwm > 250 {
        pwm = 250;
    }

    // board_setup.cpp:289: Fast PWM with ICR3 = 249 (250 ticks) => duty = (OCR3A + 1) / 250
    let duty_pct = ((pwm + 1).min(250) as f32) * 100.0 / 250.0;
    let pwm_advertised_amps = duty_pct * 0.6;

    SetpointResult {
        cc: current,
        cc_tenths: (current as u16) * 10,
        pwm_ocr: pwm as u8,
        pwm_advertised_amps,
    }
}

/// Computes the consolidated setpoint (`0.1 A` resolution) and 16-bit CP PWM (`6.0 A` floor
/// for both single-phase and three-phase) for Custom Firmware `V00.11.91`.
pub fn compute_setpoint_custom(inp: SetpointInputs, cc_co_tenths: u16) -> SetpointResult {
    let mut current_t = (inp.ccs.min(inp.cc_ca) as u16) * 10;

    if inp.cp_direct_request && current_t > 160 {
        current_t = 160;
    }

    if inp.tic_enabled {
        current_t = current_t.min((inp.cc_tic as u16) * 10);
    }

    if !inp.kit_com {
        current_t = current_t.min((inp.cc_bles as u16) * 10);
        if inp.modbus_limit_flag {
            current_t = current_t.min((inp.cc_blesh as u16) * 10);
        }
    } else {
        let cal_t = (inp.cc_el as u16) * 10;
        let m_t = cal_t.min(cc_co_tenths);
        current_t = current_t.min(m_t);
    }

    let cc_rounded = ((current_t + 5) / 10) as u8;

    // 16-bit Timer3 Fast PWM (TOP = 1999, 1000 Hz): floor at 10% (200/2000 = 6.0 A) for mono & 3-phase
    let ocr16 = (((current_t as u32) * 2000 + 300) / 600).clamp(200, 1999);

    let duty_pct = (ocr16 as f32) * 100.0 / 2000.0;
    let pwm_advertised_amps = duty_pct * 0.6;

    SetpointResult {
        cc: cc_rounded,
        cc_tenths: current_t,
        pwm_ocr: ((ocr16 * 250) / 2000).clamp(25, 250) as u8,
        pwm_advertised_amps,
    }
}

/// Formats tenths of an Ampere as `CC:XX` (whole) or `CC:XX.Y` (fractional).
pub fn format_cc_tenths(tenths: u16) -> String {
    let whole = tenths / 10;
    let frac = tenths % 10;
    if frac == 0 {
        format!("CC:{:02}", whole)
    } else {
        format!("CC:{:02}.{}", whole, frac)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_setpoint_arbitration_and_pwm_floor() {
        let base = SetpointInputs {
            ccs: 32,
            cc_ca: 32,
            cp_direct_request: false,
            tic_enabled: false,
            cc_tic: 32,
            kit_com: true,
            cc_bles: 32,
            modbus_limit_flag: false,
            cc_blesh: 32,
            cc_el: 32,
            cc_co: 16,
            is_single_phase: true,
            single_phase_detected: true,
        };
        let res = compute_setpoint(base);
        assert_eq!(res.cc, 16);
        assert!(res.pwm_ocr >= 30);

        // Stock < 6A: CC drops to 5, but PWM stays clamped at 30 (>= 7.2A advertised)
        let low = SetpointInputs { cc_co: 5, ..base };
        let res_low = compute_setpoint(low);
        assert_eq!(res_low.cc, 5);
        assert_eq!(res_low.pwm_ocr, 30);
        assert!(res_low.pwm_advertised_amps >= 6.0);

        // Three-phase PWM clamp at 55 (~13.2A)
        let tri = SetpointInputs {
            cc_co: 10,
            is_single_phase: false,
            single_phase_detected: false,
            ..base
        };
        let res_tri = compute_setpoint(tri);
        assert_eq!(res_tri.cc, 10);
        assert_eq!(res_tri.pwm_ocr, 55);
    }
}
