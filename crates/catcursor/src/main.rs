// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

mod actions;
mod app;
mod platform;
mod settings_store;
mod sound;

fn main() {
    // Platform entry point: see platform::windows / platform::linux (work in progress).
    #[cfg(target_os = "windows")]
    {
        if let Err(e) = platform::windows::run() {
            eprintln!("catcursor (windows) failed: {e}");
            std::process::exit(1);
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Err(e) = platform::linux::run() {
            eprintln!("catcursor (linux) failed: {e}");
            std::process::exit(1);
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        println!("catcursor: unsupported platform");
    }
}
