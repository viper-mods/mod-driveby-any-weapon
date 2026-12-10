# Changelog

## v0.2.7

- **Controller menus work alongside every other mod**: **L3 + R3** opens the newest mod's "VIper Mods" picker even when older mods are installed, and while any mod menu is open the game gets no controller or menu-key input at all (B no longer punches, D-pad up no longer opens the phone) until you let go of the buttons. Native DualSense under every runtime, LARP included (VIper 707533a1).

## v0.2.6

- **Controller menus**: this mod's menu now works with a controller, a native DualSense included. Press **L3 + R3** to open it (with several mods, pick it in the "VIper Mods" list); the D-pad or left stick moves, A / Cross selects, B / Circle goes back, LB / RB change pages, and L3 + R3 closes it. `[viper] pad_menu = false` in its settings turns this off (VIper aa18256e).

## v0.2.5

- **Fix: R2 (the accelerator) no longer fires the gun when the fire button is R1.** In a car the
  game reports R2 / RT as two actions at once: accelerate and a second "passenger attack" action.
  The R1 check counted that second action as R1, so pressing the gas shot the gun. Now that
  action only counts while the gas is not pressed, and the same goes for L1 against L2 (brake).
  R1 while holding R2 still shoots, and holding R1 still fires automatic weapons.
- The log (`mods/viper-driveby-any-weapon.log`) now has a line each time the buttons the fire
  check reads change: which game actions were seen and whether that fires.
- Built on VIper 8711262f.
## v0.2.4

- **Fix: no more crash when the menu opens.** The previous release was built on a VIper menu change (text that shrinks to fit) that made the game crash with a "device removed" error whenever this mod's menu opened. The menu is back to the VIper 0.2.24 one; your keys and settings are kept (VIper 8711262f).

## v0.2.3

- Built on VIper framework 9d713180: menu text that is too long now shrinks, then ends in "…".
- Shorter page titles so they fit: "Drive-By Any Weapon" and "Reticle Calibration" (the selected
  weapon and the reticle offsets are still shown on their rows).

## v0.2.2

- Repository created from the VIper monorepo (`mods/examples/driveby-any-weapon`). Same behaviour as the
  store's v0.2.2.
