# Steel Body (JACS) • 0.1.0-private

Private client preview for the original RBBB Steel chest. Requires the working UE4SS and RuneSchema loader. No JBM, JBMRBBB or TikoMods dependency.

## Install and test

1. Close the game. Use a disposable character and private world. Copy the matching preview's JACSteel folder into the existing RuneSchema/mods folder. Use Binaries/Win64/ue4ss/Mods on Steam or Binaries/WinGDK/ue4ss/Mods on Game Pass. The matching ZIP can also be extracted into that Mods directory. Install only one copy.
2. Start with JBM disabled and RuneSchema enabled. Use a female human and obtain **Steel Body (JACS)** via the item browser or try the developer console command below if available. Regular Steel Body and Steel Body (RBBB) are separate items. This preview adds no recipe.
3. Check gloves and fingers, collar, armpits, chest plate, shoulder lion, seams and the waist when mixing leg items. Walk, run, crouch, swing a weapon, change camera distance and unequip. Confirm the hands return.
4. Quit fully, enable JBM and restart. Repeat at neutral, then change Chest Day, Breast Volume, Body Fat, Muscle Gain, Lat Width and Neck Size. Try combinations, reset and re-equip. Compare with JBM off. Capture any material fallback, clipping, missing motion or crash with the platform, settings and log.
5. To remove, unequip and discard the test item on the disposable character, close the game and remove only RuneSchema/mods/JACSteel. Keep the other installed mods and settings intact.

```text
domAddItem jbm_jacs_steelarmour_body 1
```

The female mesh uses the standalone converter. The male mesh is a separately named copy of the earlier project reference fit. All four female detail levels use the full mesh for this test. This is a heavier than normal test item. Static offline validation only. No live gameplay, server or multiplayer acceptance. Do not redistribute.
