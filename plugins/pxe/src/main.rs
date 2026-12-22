#[cfg(target_os = "linux")]
#[tokio::main(worker_threads = 2)]
async fn main() -> anyhow::Result<()> {
    if std::env::args().nth(1).as_deref() == Some("--licenses") {
        println!(
            "{}\n{}",
            include_str!("../NOTICE"),
            include_str!(concat!(env!("OUT_DIR"), "/COPYING"))
        );
        return Ok(());
    }
    one_kvm_plugin_sdk::runtime::run(one_kvm_plugin_pxe::start).await
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("PXE requires Linux");
    std::process::exit(1);
}
