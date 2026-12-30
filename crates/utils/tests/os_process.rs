// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_utils::os::Process;

#[test]
fn os_process() {
    let mut process = Process::new("sh", ["-c", "echo \"Hello $WORLD!\""]);
    process.add_env("WORLD", "World");

    assert!(process.run_async());
    assert!(process.run_sync());

    assert_eq!(process.std_out(), "Hello World!\n");
    assert_eq!(process.std_err(), "");
    assert_eq!(process.exit_code(), 0);

    let mut process2 = Process::new("sh", ["-c", "while true; do sleep 1; done;"]);

    assert!(process2.run_async());
    // SAFETY: plain syscalls on the pid of the process we just started.
    unsafe {
        assert!(libc::getpgid(process2.pid()) >= 0);

        libc::kill(process2.pid(), libc::SIGKILL);
    }

    let mut process3 = Process::new(
        "sh",
        [
            "-c",
            "cat /geryueruggbuergheruger/reugiheruygyuerghuryeghyer/eruihgyuerguyerghyuerghuyergerguyer/NON_EXISTENT",
        ],
    );
    assert!(process3.run_sync());
    assert_eq!(process3.exit_code(), 1);
}
