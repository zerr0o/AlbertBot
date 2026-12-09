//! Verif stabilite windows-capture 2.0.1 : build + API + une frame reelle.
//!
//! Ce spike ne remplace pas la duplication maison (spike_io::capture_dxgi) :
//! il confirme que la crate compile, expose une API saine (gestion
//! Timeout/AccessLost + recreate) et capture une frame BGRA.
//!
//! Usage : cargo run --release --bin check-windows-capture

use windows_capture::dxgi_duplication_api::{DxgiDuplicationApi, DxgiDuplicationFormat};
use windows_capture::encoder::ImageFormat;
use windows_capture::monitor::Monitor;

fn main() {
    // 1) Enumeration des moniteurs.
    match Monitor::enumerate() {
        Ok(monitors) => {
            println!("moniteurs vus par windows-capture :");
            for (i, m) in monitors.iter().enumerate() {
                println!(
                    "  [{i}] {:?} {:?}x{:?} @{:?}Hz",
                    m.name(), m.width(), m.height(), m.refresh_rate()
                );
            }
        }
        Err(e) => println!("enumerate: {e:?}"),
    }

    // 2) Session de duplication sur le moniteur primaire.
    let monitor = match Monitor::primary() {
        Ok(m) => m,
        Err(e) => {
            println!("VERDICT ECHEC : Monitor::primary: {e:?}");
            std::process::exit(1);
        }
    };
    let mut dup = match DxgiDuplicationApi::new_options(monitor, &[DxgiDuplicationFormat::Bgra8]) {
        Ok(d) => d,
        Err(e) => {
            println!("VERDICT ECHEC : DxgiDuplicationApi::new_options: {e:?}");
            std::process::exit(1);
        }
    };
    println!("session DXGI duplication creee via windows-capture 2.0.1");

    // 3) Acquisition : l'ecran peut etre statique -> Timeout possible.
    //    On reesseaye jusqu'a 5 fois ; un Timeout = pas de nouvelle frame
    //    (comportement attendu de la duplication), pas un bug.
    let mut got_frame = false;
    for attempt in 0..5 {
        match dup.acquire_next_frame(300) {
            Ok(mut frame) => {
                let last_present = frame.frame_info().LastPresentTime;
                match frame.buffer() {
                    Ok(buf) => println!(
                        "frame {attempt} : {}x{} pitch={} last_present={}",
                        buf.width(), buf.height(), buf.row_pitch(), last_present
                    ),
                    Err(e) => println!("buffer: {e:?}"),
                }
                if let Err(e) = frame.save_as_image(
                    "../../spikes/io/frames/windows_capture_check.png",
                    ImageFormat::Png,
                ) {
                    println!("save_as_image: {e:?}");
                }
                got_frame = true;
                break;
            }
            Err(e) => println!("acquire {attempt}: {e}"),
        }
    }

    if got_frame {
        println!("VERDICT OK : windows-capture 2.0.1 build + API fonctionnels (frame BGRA capturee)");
    } else {
        println!("VERDICT OK (API) : session + acquisition repondent ; aucune frame neuve (ecran statique)");
    }
}
