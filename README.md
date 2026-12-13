# Drive-By Any Weapon

Drive-By Any Weapon: the game's own drive-by with any gun. The game lets a seated player hold only guns it has drive-by animations for; this mod lends the pistol's drive-by animation to every other gun, for the player only, so the gun stays in your hand and the game's drive-by aims and fires it.

A [VIper](https://github.com/viper-community/viper) mod for GTA VI. Install it from the mod store
in the VIper launcher.

## Building

```sh
rustup target add x86_64-pc-windows-msvc
cargo build --release --locked
```

The DLL is `target/x86_64-pc-windows-msvc/release/viper_driveby_any_weapon.dll`.

## Releasing

Bump `version` in `Cargo.toml`, add a `## v<version>` section to `CHANGELOG.md`, and merge the
change into `main` through a pull request. GitHub Actions builds and attests the DLL, and the
VIper marketplace publishes it after its checks. See
[docs/mod-repos.md](https://github.com/viper-community/viper/blob/main/docs/mod-repos.md).

Don't edit `.github/` or `CODEOWNERS`: they come from the VIper template.

## License

GPL-3.0-or-later. See `LICENSE`.

## Troubleshooting

The mod logs to `mods/viper-driveby-any-weapon.log`. For a closer look at which game controls a button drives, put `probe_controls = true` under `[mod]` in the mod's toml: it logs every change of the held controls (off by default).

## Credits

- **jordan23** (`@jordan230747`, [Discord](https://discord.com/users/1187572662147485697)) — original Shoot Any Weapon From Vehicle request & playtesting
