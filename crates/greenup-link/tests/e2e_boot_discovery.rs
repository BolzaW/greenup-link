mod common;

use common::{TestRig, TestRigOptions};
use std::time::Duration;

#[tokio::test]
async fn test_e2e_boot_single_phase_and_triphase_models() {
    // 1. 058001 (Single-phase 7.4kW / 32A with TIC + BT)
    let mut rig1 = TestRig::start(TestRigOptions::stock("058001")).await;
    rig1.wait_ready(Duration::from_secs(10)).await;
    rig1.wait_tic_detection_done(Duration::from_secs(10)).await;

    let res = rig1.http_get("/api/state").await;
    assert_eq!(res.status, 200);
    let body: serde_json::Value = res.json();
    assert_eq!(body["station"]["model"], "058001");
    assert_eq!(body["station"]["is_dual"], false);
    assert_eq!(body["station"]["capabilities"]["phases"], 1);
    assert_eq!(body["station"]["capabilities"]["min_current_amps"], 7);
    assert_eq!(body["station"]["capabilities"]["max_current_amps"], 32);
    assert_eq!(body["station"]["capabilities"]["has_tic"], true);
    assert_eq!(body["connectors"][0]["control"]["applied_limit_amps"], 32);
    assert!(!body["station"]["board_code"]
        .as_str()
        .unwrap_or("")
        .is_empty());
    rig1.shutdown_wait().await;

    // 2. 058002 (Three-phase 22kW / 32A with TIC)
    let mut rig3 = TestRig::start(TestRigOptions::stock("058002")).await;
    rig3.wait_ready(Duration::from_secs(10)).await;
    let st: serde_json::Value = rig3.http_get("/api/station").await.json();
    assert_eq!(st["model"], "058002");
    assert_eq!(st["capabilities"]["phases"], 3);
    assert_eq!(st["capabilities"]["min_current_amps"], 13);
    assert_eq!(st["capabilities"]["max_current_amps"], 32);
    assert_eq!(st["capabilities"]["max_power_kw"], 22.0);
    rig3.shutdown_wait().await;

    // 3. 058042 (Metal 2-point Type 2S + Schuko, no TIC)
    let mut rig_m = TestRig::start(TestRigOptions::stock("058042")).await;
    rig_m.wait_ready(Duration::from_secs(10)).await;
    let stm: serde_json::Value = rig_m.http_get("/api/station").await.json();
    assert_eq!(stm["model"], "058042");
    assert_eq!(stm["capabilities"]["has_schuko"], true);
    assert_eq!(stm["capabilities"]["has_tic"], false);
    assert_eq!(stm["capabilities"]["min_current_amps"], 7);
    assert_eq!(stm["capabilities"]["max_current_amps"], 20);
    rig_m.shutdown_wait().await;
}

#[tokio::test]
async fn test_e2e_auto_dual_port_discovery_058011() {
    let mut opts = TestRigOptions::stock("058011");
    opts.dual_port = true;
    opts.auto_dual_port = true;

    let mut rig = TestRig::start(opts).await;
    rig.wait_ready(Duration::from_secs(10)).await;

    // Wait for watch_auto_dual_port to auto-spawn and sync Point 2
    let snap = rig
        .wait_snapshot(
            Duration::from_secs(10),
            "dual station with 2 initialized connectors",
            |s| {
                s.station.is_dual
                    && s.connectors.len() == 2
                    && s.station.available_connectors == vec![1, 2]
            },
        )
        .await;
    assert_eq!(snap.connectors[0].id, 1);
    assert_eq!(snap.connectors[1].id, 2);

    let res = rig.http_get("/api/connectors").await;
    assert_eq!(res.status, 200);
    let conns: Vec<serde_json::Value> = res.json();
    assert_eq!(conns.len(), 2);

    let res_p2 = rig.http_get("/api/connectors/2/status").await;
    assert_eq!(res_p2.status, 200);
    let status_p2: serde_json::Value = res_p2.json();
    assert_eq!(status_p2["raw_code"], "A");

    rig.shutdown();
}

#[tokio::test]
async fn test_e2e_dip_switch_limit_and_manual_init() {
    // 058001 (32A) with DIP1=true -> 16A max step in hardware DIP table
    let mut opts = TestRigOptions::stock("058001");
    opts.dip_switches = Some([true, false, false, false]);

    let mut rig = TestRig::start(opts).await;
    rig.wait_ready(Duration::from_secs(10)).await;

    let raw_res = rig.http_get("/api/driver/raw?side=1").await;
    assert_eq!(raw_res.status, 200);
    let raw: serde_json::Value = raw_res.json();
    assert_eq!(raw["atmega"]["dip1"], "1");
    assert_eq!(raw["atmega"]["dip2"], "0");
    assert_eq!(raw["atmega"]["ccs"], 25);
    assert_eq!(raw["atmega"]["cc_el"], 25);

    // Manual POST /api/init triggers re-initialization cleanly without rewriting CCEl to 32A
    let init_res = rig.http_post_text("/api/init", "", &[]).await;
    assert_eq!(init_res.status, 200);
    rig.wait_ready(Duration::from_secs(10)).await;
    let raw_after: serde_json::Value = rig.http_get("/api/driver/raw?side=1").await.json();
    assert_eq!(raw_after["atmega"]["ccs"], 25);
    assert_eq!(raw_after["atmega"]["cc_el"], 25);

    rig.shutdown();
}

#[tokio::test]
async fn test_e2e_boot_with_dip3_fm2_and_enable_via_api() {
    // M7: Booting with DIP3=true places the board natively in FM:2 (FM2:1) at startup.
    // greenup-link preserves FM:2 (force_fm1 only resets unsupported FM:4/5/6), exposing
    // charge_authorized == false, until POST /api/charge {"action":"enable"} switches to FM2:0.
    let mut opts = TestRigOptions::stock("058001");
    opts.dip_switches = Some([false, false, true, false]);

    let mut rig = TestRig::start(opts).await;
    rig.wait_ready(Duration::from_secs(10)).await;

    let raw_boot: serde_json::Value = rig.http_get("/api/driver/raw?side=1").await.json();
    assert_eq!(raw_boot["atmega"]["dip3"], "1");
    assert_eq!(raw_boot["atmega"]["fm"], "2");
    assert_eq!(raw_boot["atmega"]["fm2"], true);
    assert!(!rig.snapshot().connectors[0].control.charge_authorized);

    // Enabling charge via REST switches to FM2:0 and sets charge_authorized == true
    let en_res = rig
        .http_post_json("/api/charge", r#"{"action":"enable"}"#, &[])
        .await;
    assert_eq!(en_res.status, 200);

    let snap_en = rig
        .wait_snapshot(
            Duration::from_secs(5),
            "charge_authorized after enable",
            |s| s.connectors[0].control.charge_authorized,
        )
        .await;
    assert!(snap_en.connectors[0].control.charge_authorized);
    let raw_en: serde_json::Value = rig.http_get("/api/driver/raw?side=1").await.json();
    assert_eq!(raw_en["atmega"]["fm2"], false);

    rig.shutdown();
}
