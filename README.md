# JBM Armour Converter

A Windows reader and standalone writer for two private proofs, the original female RBBB 3 Steel Armour chest and both vanilla-body fits of Tiko's Fighter Torso. The proof runs in .NET without starting Blender, Unreal Editor, the game or a server. It produces a private mesh interchange file and static diagnostic views. The separate Steel packer writes a private RuneSchema test item without launching Unreal Editor.

## Run locally

Use a physical F: checkout and PowerShell 7.6 with the .NET 10 SDK. Build with `./Build.ps1` or `./Build.ps1 -Offline` if the CUE4Parse 1.2.2.202610 NuGet dependency tree is already in `.work/feed`. The build script redirects temporary files, CLI home and restore caches into this checkout. Treat the checkout as private. Only use armour you have permission to convert.

1. Supply your matching UE 5.6 game data. The tested Steam and Game Pass TOC defaults and exact fingerprints are in `Reader/Program.cs`. Set `JBM_GAME_TOC` for another installation location. The stock global container must be alongside it.
2. Supply the matching `private/Luminance.usmap` and set `JBM_OODLE` to the verified local oo2core_9_win64.dll if it is outside the default UE 5.6 installation. This proof depends on that licensed decoder. It is not included.
3. For the Steel proof supply the approved private female JBM reference arrays in `private/Female.npz` and matching render UV reference in `private/FemaleUV.bin`. The C# loaders pin the exact file hashes. These are author test inputs, excluded from the repository and mesh export. Ordinary inventory needs neither file.
4. Drop one member of the original RSHCRBBB3_P trio onto **Steel Proof.cmd**, or run the following commands with your input path.

```powershell
$inputFile = 'F:\Mods\RSHCRBBB3_P.pak'
$reader = './Reader/bin/Release/net10.0/JbmArmour.exe'
& $reader $inputFile
& $reader $inputFile --steel
& $reader $inputFile --steel --gamepass
./tests/Steel.ps1 -TrioMember $inputFile
./tests/Steel.ps1 -TrioMember $inputFile -GamePass
```

Each run prints its own directory in `.work/Steam` or `.work/GamePass`. The input is opened read-only. No scripts from the mod are invoked. The scan uses UE skeletal mesh exports in recognised armour paths and names. Other meshes are outside coverage. Folder mode scans immediate trios independently. Encrypted, incomplete, partitioned and legacy PAK-only inputs are unsupported. Unrecognised layouts may be missed. The exact Steel trio is hash-checked before fitting and after export.

## Results and interpretation

- `inventory.json` lists mesh candidates, slots, skeleton, LODs, triangle counts and review flags. The original main RBBB trio contains 76 candidates. Other pieces are inventory only.
- `Steel.jbmproof` is a ZIP containing mesh.json, mesh.bin, OpacityMask.r8 and sparse target buffers. The neutral vertex record is float32 XYZ in UE centimetres, float32 UV0 and four uint8 bone/weight pairs in stock bone order. Signed int32 triangle indices follow. Morph records are int32 vertex index and float32 XYZ delta. All fields are little-endian. The mask is 1024 × 1024 with 0 hidden and 255 visible. The proof retains slot names and paths, without embedding material or body assets.
- `proof.json` reports raw, fitted unmasked and exposed-skin checks. Gaussian-like grid smoothing spreads clearance corrections across seams. Each morph starts with barycentric displacement transfer. Strong targets are smoothed with a bounded correction and retested without smoothing on failed individual checks. The four extra donor bones map to stock parents, affecting 13,693 vertices. This choice does not recreate independent soft-tissue physics.
- `Original.png`, `Vanilla.png`, `Gauntlet.png` and `Combined.png` are local orthographic previews using flat slot colours. Coral indicates skin. No donor body is used. The combined example uses BreastVolume 1, BodyFat 0.75 and ChestDay 0.5.
- The Steel-specific glove mask covers the hands beyond the guards. Geometry checks omit fully covered hand faces on both reference meshes and retain boundary faces. UV coverage is sampled separately. This approximates masking and does not reproduce shader filtering. The raw hand crossings are expected to be hidden only when the item actually supplies the mask.
- Each storefront regression checks both neutral surfaces, 59 independent target weights of 1 and two combinations. Non-coplanar triangle crossings and near-surface signed distances are checked independently. Negative signs are checked with three ray votes on the full skin. Review the NeckSize sign discrepancies, plate shape under combined morphs and hand mask edges in game. No animated poses, self-intersection guarantee, full slider range or runtime JBM recognition are implied.

## Private Steel mod

See [Test-Steel.md](Test-Steel.md) for the private test procedure. Build the reader first. Pass the verified Steam or Game Pass proof from the inventory run to the packer.

```powershell
./Pack-Steel.ps1 -Proof 'F:\path\to\Steel.jbmproof' -WithInstalledMods
```

The packer needs the adjacent passing proof.json, the 72 private files listed in Writer/templates.json under private/Steel56, and the project-local retoc Windows executable at Tools/retoc/retoc.exe (SHA-256 A145F3557EC60B163ED1B78B2F380232D2753FA30350C8013C98E171DB3AE7E7). Preserve its separate licence. The template inputs are a one-time, verified subset of the authorised project-owned M404 Steel cook. No build reads the old project. The packer uses the pinned female UE 5.6 package envelope, skeletons, existing male reference fit, material shaders, textures and native item templates. Those private inputs and the game decoder are intentionally absent from Git.

The writer replaces the female render data, compresses position and tangent-Z morph deltas in groups of 64, rebuilds section skin palettes and morph metadata, and writes the hand mask as a BC1 mip chain. It keeps the package's four inline LOD records at full resolution for the test. The earlier template's two unused tuck exports are outside the 59 active target list. No source body is shipped. A fixed-width JACS name substitution in legacy package headers precedes a fresh UE5_6 Zen conversion. This layout is specific to the fingerprinted Steel template. Do not reuse these offsets against an unknown asset.

Each job under .work/Steel gets its own tree, stage/JACSteel, ownership and client reports, manifest and ZIP. Both stock storefronts are tested. The optional -WithInstalledMods check additionally loads the local JBM and JBMRBBB IoStore files in the reader only. It expects both installed on both platforms. Stock-only tests use neither. Do not set JBM_GAME_TOC when packing both clients. This workstation's default game paths are in Reader/Program.cs.

The audit resolves imported packages and public exports, checks both mesh data records, compares all female positions, indices, UV0, skin weights by bone, tangent frames and decoded morph displacements, and checks the top mask mip. The registry creates one separately identified item without a recipe or item overrides. A passed audit cannot establish in-game shader behaviour, actual slider binding, motion, mask filtering or multiplayer safety.

## Vanilla source proof with Tiko's Fighter Torso 1.0.0

Drop a permitted TikoMods 1.0.0 ZIP or its complete `TikoOSRS_FighterTorso` folder on **Fighter Converter.cmd** and choose a mode. The launcher needs PowerShell 7 on PATH and the built reader. It prints the ZIP path and leaves the install alone. Both modes need the local retoc and reader prerequisites, Female.npz, FemaleUV.bin and Male.npz. The Steel templates are unnecessary for this proof.

| Choice | Keep installed | Result |
| --- | --- | --- |
| 1 • Add-on (default) | Original module and JACFighter | A second test item referring to the original material slots, masks and icon |
| 2 • Standalone | JACFighterStandalone only | Replacement with the original Fighter Torso identity and recipe, two converted meshes, two wearable records and thirteen local material and texture packages |

Use the same choices from PowerShell. A single trio member also works for AddOn. Standalone needs the item and recipe in the original module layout, so supply the full folder or ZIP.

```powershell
./Pack-Fighter.ps1 -TrioMember 'F:\Mods\TikoMods.zip' -Mode Standalone -WithInstalledMods
./Pack-Fighter.ps1 -TrioMember 'F:\Mods\TikoOSRS_FighterTorso' -Mode AddOn -WithInstalledMods
./tests/Fighter.ps1 -Job '<printed F: job directory>'
```

Each fresh job in .work/Fighter contains a stage, ownership check, ZIP, manifest and client reports. Both stock storefronts are checked. Use -WithInstalledMods to run the additional two JBM checks required by the regression script. See [Test-Fighter.md](Test-Fighter.md) for the different install layouts. Keep both outputs private.

The standalone packer uses the pinned Steam global metadata and retoc to recover only the thirteen required non-mesh packages. It changes their package references to /Game/JBM/JACFit/v1/ and rebuilds the Zen tables. Validation compares all cooked export payloads and eight bulk streams byte for byte. The original is open in a separate comparison provider and cannot satisfy runtime dependencies. The two editions share the converted mesh paths. Install one edition at a time.

The UE 5.6 writer preserves each single-LOD neutral render buffer, slot order, rig and wearable settings. The female fit uses body UV correspondence to generate a fixed target, then transfers sliders at the fitted positions. The male fit transfers sliders directly. Readback checks the original buffers, resolved references, decoded deltas, mask intersections and a three-slider combination. No body or head is included.

Only the two pinned meshes are supported. The writer rejects changed inputs before using fixed offsets. Do not apply this layout to other mods, streamed LODs, Chaos Cloth, different exports or a different game build.
