# Fighter Torso (JAC) • 0.1.0-private

Use only for private testing with your permitted Tiko Developments Fighter Torso 1.0.0. Keep the original TikoOSRS_FighterTorso module installed. It provides the icon, materials, textures and body masks. Keep UE4SS and RuneSchema enabled in both runs. JBM is optional. This preview contains converted armour geometry. Do not redistribute it.

1. Close Dragonwilds. Use a disposable character and private world. Extract the ZIP into the existing UE4SS Mods folder once. The resulting path should end in `ue4ss/Mods/RuneSchema/mods/JACFighter/mod.json`. Use `Binaries/Win64` for Steam or `Binaries/WinGDK` for Game Pass.
2. With JBM disabled, compare **Fighter Torso (JAC)** to Tiko's **Fighter Torso** on both human bodies. Use an item browser or try the console command below if available. The test item has its own save identity and no recipe. Check shoulder straps, underarms, waist, wrists and finger gaps. Run, swing, crouch and change equipment. Check that hidden skin and clothing return on unequip.
3. Quit fully. Enable JBM and restart. Repeat at neutral. Compare the female torso with the original to see whether the fixed shape takes effect. Try Chest Day, Biceps and Hand Size individually, then together at half strength. Try Body Fat and reset. Watch both slots for missing textures or a grey checkerboard. Report the platform, body, slider values and whether the issue also affects the original.
4. Unequip and discard the test item on the disposable character. Quit fully and remove only `RuneSchema/mods/JACFighter`.

```text
domAddItem jac_fighter_torso 1
```

## Offline limits

The JBM neutral simulation assumes JBM sets the female StandardShape target to 1. It does not execute JBM or the item loader. The fit diagnostic counts armour triangles intersecting skin where the original 512-pixel BC1 mask samples as visible. It checks intersecting edges without animation, filtering, cloth or runtime hiding. The source already has crossings, especially around the gloves. These counts cannot establish whether clipping is visible in play.

The original material has no explicit morph usage flag in the cooked property list. A fallback material or absent deformation remains possible with sliders active. A missing shader permutation may require a morph-enabled material cook. Do not edit usage flags to stand in for compiled shaders.
