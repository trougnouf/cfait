// SPDX-License-Identifier: GPL-3.0-or-later
//! A password resolved from the keyring stays in the in-memory config cache.
//! Loading again must not mistake it for a plaintext `password` line in
//! config.toml and write it back to the keyring: providers such as KeePassXC
//! ask the user to confirm every access.
//!
//! This lives in its own test binary because the keyring store is global.

use cfait::config::Config;
use cfait::context::{AppContext, TestContext};

#[test]
fn reloading_from_the_cache_does_not_rewrite_the_keyring() {
    keyring_core::set_default_store(keyring_core::mock::Store::new().unwrap());

    let ctx = TestContext::new();
    std::fs::write(
        ctx.get_config_file_path().unwrap(),
        "url = \"https://dav.example.com/\"\nusername = \"bob\"\n",
    )
    .unwrap();

    let entry = keyring_core::Entry::new("cfait", "bob@dav.example.com").unwrap();
    entry.set_password("first").unwrap();
    assert_eq!(
        Config::load_with_credentials(&ctx).unwrap().password,
        "first"
    );

    // Changed behind our back: a second load that writes would undo this.
    entry.set_password("second").unwrap();
    Config::load_with_credentials(&ctx).unwrap();

    assert_eq!(entry.get_password().unwrap(), "second");
}
