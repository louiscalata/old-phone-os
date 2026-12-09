// SPDX-License-Identifier: GPL-3.0-or-later

use opos_duo::{
    cli,
    runner::{InstallRunner, RealRunner, WritePolicy},
};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let read = RealRunner;
    let write = InstallRunner {
        policy: WritePolicy {
            allow_persistent_boot_flash: false,
            allow_rollback_restore: args.first().is_some_and(|arg| arg == "restore"),
            allow_rootfs_push: args.first().is_some_and(|arg| arg == "stage"),
        },
    };
    let code = cli::run_with(
        &args,
        &read,
        &write,
        &mut std::io::stdout(),
        &mut std::io::stderr(),
    );
    std::process::exit(code);
}
