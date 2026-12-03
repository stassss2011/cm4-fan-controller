#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

#[cfg(any(target_os = "linux", test))]
mod config;
#[cfg(any(target_os = "linux", test))]
mod fan;
#[cfg(any(target_os = "linux", test))]
mod policy;
#[cfg(any(target_os = "linux", test))]
mod sensors;

#[cfg(target_os = "linux")]
mod service;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    if let Err(error) = service::main() {
        eprintln!("cm4-fan-controller: {error}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("cm4-fan-controller requires Linux");
}
