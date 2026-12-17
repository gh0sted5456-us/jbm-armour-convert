# Fighter Torso • private test

Close Dragonwilds and use a disposable character in a private world. Both editions require UE4SS and RuneSchema. JBM is optional. Keep your original download outside the game. Use only your permitted copy of Tiko Developments' Fighter Torso 1.0.0. Do not redistribute either conversion.

## Standalone replacement

1. Open `Binaries/WinGDK/ue4ss/Mods/RuneSchema/mods` on Game Pass or `Binaries/Win64/ue4ss/Mods/RuneSchema/mods` on Steam.
2. Remove the original `TikoOSRS_FighterTorso` and the add-on `JACFighter` from that folder if present. Leave other Tiko modules alone.
3. Extract the standalone ZIP into that same folder. Check that `JACFighterStandalone/mod.json` is directly beneath it. Keep the licence and INSTALL.txt inside the module.
4. With JBM off, check the icon, craft **Fighter Torso** at the Armour Bench and equip it on both human bodies. If the developer console is available, try `domAddItem tikoosrs_fighter_torso 1`. Check torso and glove textures, wrists, waist, movement and re-equipping. Quit, enable JBM, restart and repeat with Chest Day, Biceps and Hand Size. Reset sliders and check for material fallback.
5. For rollback, close the game, remove JACFighterStandalone and restore Tiko's original folder. The replacement retains the internal name and persistence ID and registers the item under its own RuneSchema path. Existing saves and references from other mods are untested.

## Add-on

Remove JACFighterStandalone before installing the add-on. Keep the original TikoOSRS_FighterTorso installed for its materials, textures, masks and icon.

1. Close Dragonwilds. Use a disposable character and private world. Extract the ZIP into the existing UE4SS Mods folder once. The resulting path should end in `ue4ss/Mods/RuneSchema/mods/JACFighter/mod.json`. Use `Binaries/Win64` for Steam or `Binaries/WinGDK` for Game Pass.
2. With JBM disabled, compare **Fighter Torso (JAC)** to Tiko's **Fighter Torso** on both human bodies. Use an item browser or try the console command below if available. The test item has its own save identity and no recipe. Check shoulder straps, underarms, waist, wrists and finger gaps. Run, swing, crouch and change equipment. Check that hidden skin and clothing return on unequip.
3. Quit fully. Enable JBM and restart. Repeat at neutral. Compare the female torso with the original to see whether the fixed shape takes effect. Try Chest Day, Biceps and Hand Size individually, then together at half strength. Try Body Fat and reset. Watch both slots for missing textures or a grey checkerboard. Report the platform, body, slider values and whether the issue also affects the original.
4. Unequip and discard the test item on the disposable character. Quit fully and remove only `RuneSchema/mods/JACFighter`.

```text
domAddItem jac_fighter_torso 1
```

## Offline limits

The JBM neutral simulation assumes JBM sets the female StandardShape target to 1. It does not execute JBM or the item loader. The fit diagnostic counts armour triangles intersecting skin where the original 512-pixel BC1 mask samples as visible. It checks intersecting edges without animation, filtering, cloth or runtime hiding. The source already has crossings, especially around the gloves. These counts cannot establish whether clipping is visible in play.

Version 0.3.0 switches to a cooked morph-capable JBM parent with the original colour and normal textures. The ORM maps remain in the instances, but roughness and metallic response come from scalar parameters. Check the icon, texture details and surface finish with sliders off and on. Check the shoulders, neckline and chest while walking down stairs, sprinting and turning. The female torso adds left and right JBM chest bones. Offline translation tests cannot establish live CopyPose behavior or skin clearance. Verify vanilla animation with JBM absent too.

## Checking the add-on dependency

The add-on contains two converted meshes, two wearable records, two material instances and a morph-capable parent. It needs TikoOSRS_FighterTorso for textures, body masks and icon. Checking the original texture references alone does not verify all shader imports. Use the same reader version as the package.

With the reader built, use PowerShell 7 from the converter root. Set `$jac` to the installed JACFighter directory. Omit `-GamePass` for Steam. Use `-WithJbm` to include installed JBM containers.

```powershell
./Test-FighterDependency.ps1 -JacRoot $jac -GamePass
```

If the original folder is absent, add `-TikoZip` with the path to your own TikoMods 1.0.0 download. This verifies and stages only the six unchanged Fighter Torso files on F:. Close the game, copy the resulting TikoOSRS_FighterTorso folder beside JACFighter, then repeat the check without `-TikoZip`. No script installs files. Leave the remaining Tiko modules out of this test.

Compare the original and converted item with JBM off first. If both display correctly until sliders activate, record which slot loses its material and whether resetting the sliders restores it. This separates missing dependency issues from possible morph shader compatibility issues.

For an isolated standalone check, pass the JACFighterStandalone folder to the same command without -TikoZip. It checks for conflicts with the original and the add-on, then checks the material links with only the replacement mounted alongside the game and optional JBM.
