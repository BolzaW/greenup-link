mod common;

use common::{TestRig, TestRigOptions};
use greenup_simulator::worker::UserEvent;
use std::time::Duration;

#[tokio::test]
async fn test_e2e_auth_methods_and_kiosk_mode() {
    let mut opts = TestRigOptions::stock("058042");
    opts.api_token = Some("super-secret-e2e-token".to_string());
    opts.kiosk_mode = true;

    let mut rig = TestRig::start(opts).await;
    rig.wait_ready(Duration::from_secs(10)).await;

    // 1. /api/auth/status always returns 200
    let auth_st: serde_json::Value = rig.http_get("/api/auth/status").await.json();
    assert_eq!(auth_st["auth_required"], true);
    assert_eq!(auth_st["kiosk_mode"], true);

    // 2. Kiosk mode allows read-only GETs without token
    assert_eq!(rig.http_get("/api/state").await.status, 200);
    assert_eq!(rig.http_get("/api/sessions").await.status, 200);
    assert_eq!(rig.http_get("/api/logs").await.status, 200);

    // 3. Control POST endpoints require token (401 without auth)
    assert_eq!(
        rig.http_post_text("/api/current/16", "", &[]).await.status,
        401
    );
    assert_eq!(
        rig.http_post_json("/api/charge", r#"{"action":"enable"}"#, &[])
            .await
            .status,
        401
    );
    assert_eq!(
        rig.http_post_text("/api/command", "BT?", &[]).await.status,
        401
    );

    // 4. Bearer, X-API-Key, and Basic Auth all succeed
    assert_eq!(
        rig.http_post_text(
            "/api/current/16",
            "",
            &[("Authorization", "Bearer super-secret-e2e-token")]
        )
        .await
        .status,
        200
    );
    assert_eq!(
        rig.http_post_text(
            "/api/current/14",
            "",
            &[("X-API-Key", "super-secret-e2e-token")]
        )
        .await
        .status,
        200
    );
    // Basic base64("evcc:super-secret-e2e-token") = "ZXZjYzpzdXBlci1zZWNyZXQtZTJlLXRva2Vu"
    assert_eq!(
        rig.http_post_json(
            "/api/voltage",
            r#"{"voltage":232.0}"#,
            &[(
                "Authorization",
                "Basic ZXZjYzpzdXBlci1zZWNyZXQtZTJlLXRva2Vu"
            )]
        )
        .await
        .status,
        200
    );

    rig.shutdown_wait().await;

    // 5. Standard mode (kiosk_mode = false) rejects even GET /api/state without token
    let mut strict_opts = TestRigOptions::stock("058042");
    strict_opts.api_token = Some("strict-token".to_string());
    strict_opts.kiosk_mode = false;
    let mut rig_strict = TestRig::start(strict_opts).await;
    assert_eq!(rig_strict.http_get("/api/state").await.status, 401);
    assert_eq!(
        rig_strict
            .http_get_auth("/api/state", &[("Authorization", "Bearer strict-token")])
            .await
            .status,
        200
    );
    rig_strict.shutdown_wait().await;
}

#[tokio::test]
async fn test_e2e_sniffer_mode_is_strictly_passive_over_pty() {
    let mut opts = TestRigOptions::stock("058042");
    opts.sniffer_mode = true;

    let mut rig = TestRig::start(opts).await;

    // Wait for USB serial link open & spontaneous boot frame `State:A` (no init_completed TX handshake occurs!)
    let snap = rig
        .wait_snapshot(
            Duration::from_secs(6),
            "sniffer sees State:A from boot",
            |s| {
                s.station.serial_connection.sniffer_mode
                    && s.station.serial_connection.status
                        == greenup_driver::SerialStatus::UsbConnected
                    && !s.connectors.is_empty()
                    && s.connectors[0].status.raw_code == "A"
            },
        )
        .await;
    assert_eq!(snap.connectors[0].status.raw_code, "A");

    // Verify ATmega simulator received ZERO TX commands from greenup-link (`kit_com` stayed false!)
    assert!(
        !rig.worker1.snapshot().state.rpi_mode,
        "In sniffer mode greenup-link must NEVER send RaspberryPiModeOK or any TX command"
    );

    // Passive RX telemetry still updates HTTP API when vehicle plugs and charges
    rig.trigger_p1(UserEvent::Plug).await;
    rig.wait_connector_state(1, "B", Duration::from_secs(6))
        .await;
    rig.trigger_p1(UserEvent::Charge).await;
    rig.wait_connector_charging(1, Duration::from_secs(8)).await;

    // Still zero TX commands sent to ATmega
    assert!(!rig.worker1.snapshot().state.rpi_mode);

    // Control REST APIs must return 403 Forbidden
    assert_eq!(
        rig.http_post_text("/api/current/16", "", &[]).await.status,
        403
    );
    assert_eq!(
        rig.http_post_json("/api/charge", r#"{"action":"disable"}"#, &[])
            .await
            .status,
        403
    );
    assert_eq!(
        rig.http_post_text("/api/command", "BT?", &[]).await.status,
        403
    );
    assert_eq!(rig.http_post_text("/api/init", "", &[]).await.status, 403);
    assert_eq!(rig.http_post_text("/api/reset", "", &[]).await.status, 403);

    rig.shutdown_wait().await;
}
