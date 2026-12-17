# JBM Armour Converter

A Windows reader and offline geometry proof for the **original female RBBB 3 Steel Armour chest**. The proof runs in .NET without starting Blender, Unreal Editor, the game or a server. It produces a private mesh interchange file and static diagnostic views. It cannot write or install a Dragonwilds package yet.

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

## Next milestone

Implement and independently read back a UE 5.6 skeletal mesh writer, including tangent data, skinning, compressed morph streams, shaders and IO Store references. Keep new owned packages under `/Game/JBM/`. Register an isolated test wearable and verify dependency closure with JBM absent, then verify actual morph activation, glove coverage, movement and LOD behaviour with JBM enabled. The current prototype neither mounts nor replaces any item. Keep all runtime notices, including the project-owned licence at each owned mod root. No third-party inputs or decoder binaries may be redistributed as part of this source checkout.
