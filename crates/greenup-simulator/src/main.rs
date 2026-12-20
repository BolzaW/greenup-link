use clap::Parser;
#[cfg(unix)]
use greenup_simulator::cli::SimulatorCli;
#[cfg(unix)]
use greenup_simulator::engine::EngineConfig;
#[cfg(unix)]
use greenup_simulator::pty::PtyPair;
#[cfg(unix)]
use greenup_simulator::worker::AtmegaWorker;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    author,
    version,
    about = "High-fidelity hardware simulator for Legrand Green'Up Premium charging stations"
)]
struct Args {
    /// Enable dual charge point mode (Point 1 on /tmp/ttyUSB0, Point 2 on /tmp/ttyUSB1)
    #[arg(long, default_value_t = false)]
    dual: bool,

    /// Enable custom patched firmware profile (V00.11.91) instead of stock V01.19.02
    #[arg(long, default_value_t = false)]
    custom_fw: bool,

    /// Official Legrand station commercial reference (e.g. 058001, 058013)
    #[arg(long, default_value = "058013")]
    model: String,

    /// Symlink path for Point 1 (Right socket)
    #[arg(long, default_value = "/tmp/ttyUSB0")]
    port1: PathBuf,

    /// Symlink path for Point 2 (Left socket)
    #[arg(long, default_value = "/tmp/ttyUSB1")]
    port2: PathBuf,
}

#[cfg(unix)]
fn engine_banner_info(worker: &AtmegaWorker) -> (String, u8) {
    let eng = worker.engine.lock().unwrap();
    (
        eng.board.eeprom.software_version.clone(),
        eng.config.max_hardware_amps,
    )
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();

    println!("\x1b[1;32m===========================================================\x1b[0m");
    println!("\x1b[1;32m        GREEN'UP HARDWARE SIMULATOR (ATmega2560)           \x1b[0m");
    println!("  Model: \x1b[1;33m{}\x1b[0m", args.model);
    println!(
        "  Mode:  \x1b[1;36m{}\x1b[0m",
        if args.dual {
            "Dual-Point (Point 1 Right + Point 2 Left)"
        } else {
            "Single-Point (Point 1 Right)"
        }
    );
    println!("\x1b[1;32m===========================================================\x1b[0m");

    #[cfg(unix)]
    {
        // 1. Initialize Point 1
        let pty1 = PtyPair::new(Some(&args.port1))?;
        println!(
            "🔌 Point 1 PTY ready: \x1b[1m{}\x1b[0m -> {:?}",
            pty1.slave_path.display(),
            args.port1
        );
        let cfg1 = EngineConfig::for_reference(&args.model, 1).with_custom_firmware(args.custom_fw);
        let (worker1, _handle1) = AtmegaWorker::spawn(pty1, cfg1)?;
        let (fw1, max1) = engine_banner_info(&worker1);
        println!(
            "⚡ Point 1 Engine active (Side: 1, FW: {}, Max: {}A)",
            fw1, max1
        );

        // 2. Initialize Point 2 (if enabled)
        let worker2 = if args.dual {
            let pty2 = PtyPair::new(Some(&args.port2))?;
            println!(
                "🔌 Point 2 PTY ready: \x1b[1m{}\x1b[0m -> {:?}",
                pty2.slave_path.display(),
                args.port2
            );
            let cfg2 =
                EngineConfig::for_reference(&args.model, 2).with_custom_firmware(args.custom_fw);
            let (w2, _handle2) = AtmegaWorker::spawn(pty2, cfg2)?;
            let (fw2, max2) = engine_banner_info(&w2);
            println!(
                "⚡ Point 2 Engine active (Side: 2, FW: {}, Max: {}A)",
                fw2, max2
            );
            Some(w2)
        } else {
            None
        };

        // 3. Gestionnaire CLI interactif
        let cli = SimulatorCli::new(worker1, worker2);

        // Capture Ctrl+C in parallel with the interactive prompt
        tokio::select! {
            _ = cli.run_interactive_loop() => {},
            _ = tokio::signal::ctrl_c() => {
                println!("\n🛑 Interrupted by Ctrl+C.");
            }
        }

        println!("🛑 Cleaning up simulator and removing virtual serial symlinks...");
    }

    #[cfg(not(unix))]
    {
        eprintln!("❌ PTY simulation is only supported on Linux / WSL environments.");
    }

    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_engine_banner_info_does_not_deadlock_on_single_and_dual_workers() {
        let pty1 = PtyPair::new_anonymous().unwrap();
        let cfg1 = EngineConfig::for_reference("058002", 1).with_custom_firmware(true);
        let (w1, h1) = AtmegaWorker::spawn(pty1, cfg1).unwrap();
        let (fw1, max1) = engine_banner_info(&w1);
        assert_eq!(fw1, "V00.11.91");
        assert_eq!(max1, 32);

        let pty2 = PtyPair::new_anonymous().unwrap();
        let cfg2 = EngineConfig::for_reference("058011", 2);
        let (w2, h2) = AtmegaWorker::spawn(pty2, cfg2).unwrap();
        let (fw2, max2) = engine_banner_info(&w2);
        assert_eq!(fw2, "V01.19.02");
        assert_eq!(max2, 20);

        h1.abort();
        h2.abort();
    }
}
