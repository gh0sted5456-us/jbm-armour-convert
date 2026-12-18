# JBM Armour Converter

A Windows ZIP scanner and armour converter with automatic fitting for compatible Vanilla-source meshes, dedicated TikoMods 1.0.0 recipes and an optional RBBB 3 Steel chest proof. The local reader and writer operate on supported cooked data without launching Blender, Unreal Editor or the game.

## Private portable Windows build

Copy just **JBM Armour Converter.exe** from `.work/portable/dist` to a folder of your choice. The EXE carries the reader, mesh writer, PowerShell, .NET runtime, retoc, mapping, JBM fitting data, armour reference index and approved notice. It checks its embedded manifest, extracts the files into a versioned working folder and verifies them on reuse. The folder defaults to F: or D: under **JBM Armour Converter** and falls back to local app data on other PCs. Set `JAC_DATA_DIR` to an absolute writable directory to choose the location. **Open output folder** shows your converted ZIP. Keep the working folder while you need those exports.

The current build needs Windows x64, WebView2, a matching Dragonwilds installation and the pinned licensed Oodle decoder. It checks common Steam, Xbox Games and UE 5.6 locations. For custom installations set `JAC_STEAM_TOC` or `JAC_GAMEPASS_TOC` to the full main game .utoc path and `JBM_OODLE` to the verified oo2core_9_win64.dll. Each detected game build is checked during packaging. JBM is optional for wearing supported standalone armour. It enables runtime morphs. This build contains private author data and is for local testing only.

### Automatic fitting in 0.7.1

For script-bound equipment the reader can associate literal item IDs, internal names, slots and mesh suffixes with a unique female/male pair from the same module. Scripts are read as text only. Items that share a physical pair share the Jiggle setting. Select all linked items for a standalone replacement. The writer updates compatible OWNED_FILES inventories for changed files and notices. The author’s original ZIP is never modified.

Use `tests/Hydra.ps1 -ZipPath <original ZIP> -Job <portable job directory>` to validate the optional Hydra 0.2.0-alpha2 test collection. This test expects the full selection with jiggle on. No fixture assets are stored in Git.

Drop a ZIP, choose Vanilla and review the matched pieces. A matching mod name or archive fingerprint is unnecessary for automatic fitting. The reader checks the actual cooked armour skeleton, bone names and parent relationships against a bundled index of JBM overrides. **Details** shows the matching paths and evidence. A matching original path or a unique triangle layout can narrow the list. If several overrides share the rig, the UI reports a shared rig and lists candidates. The converter projects JBM body displacements at the garment's own vertices. It never copies a different garment's geometry, skin or raw morph indices.

The automatic route uses **Standalone**. It keeps the source ZIP layout, including unrelated modules, scripts and notices. Only use trusted archives with permission. Replace the original with the output, keeping your download outside the game. Add-on creation still needs a recipe for new items and dependencies. Conversion does not guarantee live JBM control of a new mod path or correct fit under every pose. Test with JBM disabled and enabled.

The writer currently accepts a single inline LOD with a compatible UE 5.6 Zen export, supported material imports, and an indexed female or male torso, leg or helmet rig. Existing morphs, cloth, conflicting slots, unsupported imports, and signed or partitioned containers require separate handling. The writer reads the property fragments, optional vertex colours, bone lists and section palettes. Motion uses named parents with fixed 8-bit weight buffers of 4, 8 or 12 influences per vertex. Tests cover 4 and 8 influences. Turn off Jiggle for a piece if its motion transfer fails. Automatic matching scans up to 12 complete trios within a 256 MiB combined budget and 128 MiB per member. It inspects up to 4,096 asset keys and 128 armour meshes per container. Automatic export checks a 1 GiB uncompressed ZIP limit.

Each job checks the source hash again, retains the original container ID, compares every IoStore chunk, reopens the selected meshes and verifies the decoded quantized morph positions, material paths, skeleton, neutral positions, triangles and optional motion. It hashes every output ZIP member. Run `tests/Automatic.ps1 -ZipPath <original ZIP>` against the permitted TikoMods test collection after building the index. This regression combines a renamed module with a bare helmet trio and checks that already converted meshes cannot be processed twice.

**Build and test** with `./Build-Portable.ps1` after the offline caches, private inputs and tools are provisioned. Use `-RefreshIndex` to regenerate the index from the installed Steam JBM armour overrides after an update. The initial build generates it automatically. The archive contains no input mod ZIP or game decoder. Keep all private inputs and builds out of Git.

Run the portable EXE with `--ui-check` for an unattended WebView2 check. Use `--verify-portable "<original TikoMods ZIP>"` to run the full private mesh-only conversion. Append `--rigid-legs` to test independent torso and leg settings. Run `tests/Trios.ps1 -ZipPath <original ZIP>` in the development checkout to check wrapped, renamed, edited and incomplete archives. The working folder receives `.work/self-test.json` with the ZIP location and comparisons. Check the job with `tests/Batch.ps1` and run `tests/References.ps1 -ZipPath <original ZIP> -Runtime <extracted runtime folder>` on a dual-install test PC to verify matching on both storefronts.

## Windows development preview

Run **JBM Armour Converter.exe** from the project root. If the previous app was open during the build, use **JBM Armour Converter Preview.exe** for the updated window. Drop one mod or browse. **Source body** means the body the author built the armour for. Vanilla is the only default. The original TikoMods 1.0.0 ZIP and Fighter Torso folder select Vanilla. The reader verifies the original package and both Iron Armour skeleton and animation blueprint references before recommending the JBM rig. That recommendation is automatic for this pinned module. Drop the mod, check the source, choose Add-on or Standalone, click Convert and use Open output folder. The app never installs or removes mods.

**Optional RBBB source** — Drop `Desktop/Optional/RBBB.jbm-source.json` on the converter to enable RBBB. It installs only an allowlisted JSON profile in the local Sources folder. Remove that profile and restart to return to Vanilla only. A release could supply this small file separately on GitHub. It contains no source mesh or runnable plug-in code. The only RBBB recipe at present is a separate Steel chest item, with the original female container as input. No whole-set conversion or arbitrary plug-in is supported.

Build with `./Build-Desktop.ps1 -Offline` when both caches are populated. Use Windows x64, Rust stable MSVC, Visual Studio C++ build tools, Windows SDK and WebView2. Keep Cargo home on F: or D:. The launcher is a Rust interface over the local .NET reader and PowerShell packers. Keep it with this checkout, its tools and private author data. The zipped preview is a runtime mod, independent of the desktop tools. The desktop build runs Rust tests and a hidden WebView2 smoke test. Use a pre-provisioned toolchain and the local caches for reproducible offline builds.

### TikoMods batch preview

Drop a ZIP containing one or more complete, unchanged TikoMods 1.0.0 armour modules, choose Vanilla, select your pieces and use Standalone patch or explicitly choose Add-on. Search the collection or filter it by slot. **Select all** selects every supported piece. **Select visible** affects only the current results. **Clear all** clears the full selection. Unsupported items remain visible for review. The original 18-module ZIP contains 52 wearable records. Version 0.6.1 converts 14 torso, 13 leg and 14 helm or hood definitions across seven modules. They use 34 distinct female and male meshes. Nine partyhats and two capes stay unchanged. Fancy Boots uses a consumable and a script, outside these wearable records. The other modules are left out of the export. Drop a Fighter Torso folder for just that item.

For a standalone patch remove the corresponding original modules and their previous JAC variants first. Keep the original download outside the game. Only modules containing selected items appear in the ZIP. Replace or keep only the modules named in its install report. Each metal colour shares the torso, leg and helm meshes with other colours. A partial colour selection blocks patching. Select every colour for that slot or clear them all.

**Jiggle** appears on each compatible Vanilla chest and leg row after the scan. It defaults to on. Chest pieces receive chest and belly weights. Leg pieces receive thigh, buttock and belly weights. Turn it off before converting rigid plate to retain the source skinning. Both settings keep shape controls. Each piece has its own setting. Colours sharing a physical mesh stay linked. Search and slot filters preserve these choices. Helmets have no switch. The separate RBBB Steel proof keeps its existing rig.

Helms and hoods get the body morphs that influence the neck and surrounding surface. They retain their original skeleton and materials, including hair cards. They do not receive jiggle bones or a full face slider set. Test the fit of unusual faces and hair in game.

Original-path Tiko conversions need the JBM M418 equipment sync update for live body control mirroring. Older versions skip the mod paths. With JBM enabled, allow the desired motion regions in the player's through-armour settings. A rigid conversion leaves body settings alone, so check for clipping when moving. For a vanilla test, disable JBM and check neutral fit while walking and crouching.

The private build writes one ZIP under `.work/Batch/<job>`. Read `INSTALL-AND-REPORT.txt` in the archive. Use one mode only. Close the game and use a disposable character. Do not redistribute the converted assets.

- **Standalone patch** is the default for the verified TikoMods collection and complete Fighter Torso module. The converter adds the JBM morph buffers and any requested motion weights, then writes those meshes back under their existing package IDs in a separate export. The original mod folders, metadata, item definitions, recipes, scripts and material references stay intact. Original shaders may show a grey fallback when morphs activate. The reader rejects changed mesh paths, skeleton paths, material bindings and non-mesh chunk changes.
- **Legacy shader build** is available only through the separate PowerShell recipes with `-Mode Standalone`. It redirects mesh paths and replaces TikoOSRS_Ahrims, TikoOSRS_Bandos, TikoOSRS_DragonArmour, TikoOSRS_FighterTorso and TikoOSRS_MetalArmour. Remove those modules and corresponding JAC add-ons before installation. Mixed modules retain recipes, save IDs, the original dependency containers and the Ahrim's staff script. Their armour definitions point to separate converted assets. Fighter Torso uses its existing self-contained JACFighterStandalone recipe.
- **Add-on** keeps the original modules installed and uses separate paths. Remove standalone replacements first. The additional items have independent IDs and no crafting recipes. Use the item browser or console for testing, for example `domAddItem jac_bandos_chestplate 1`.

**Details** shows the female and male wearable references, skeletal mesh, skeleton, bone count, LOD count, LOD 0 vertex count, material paths and morph names. The reader checks the item's explicit slot, the cloned game's `WearableEquipmentData.Slot` and recognised male and female mesh-data references. The pinned mapping identifies an omitted zero slot on stock wearable items as Head. Conflicts remain view-only. A question mark marks a hint from a stat row when no authoritative assignment is available. That hint cannot enable conversion. Stock slot lookup needs the verified game, decompressor and mapping. If unavailable, the inventory stays read-only.

Drop the mod ZIP directly. No manual extraction is needed. The scanner groups `.pak`, `.utoc` and `.ucas` by folder and filename stem, ignoring case, including nested wrapper folders. Click the trio count for paths and missing, duplicate or empty companions. Bare trios without module metadata can show individual meshes for each body. A complete set of filenames alone cannot establish a safe conversion. Unrecognised layouts remain view-only.

The scanner follows each wearable's `SoftSkeletalMesh` to the actual skeleton. For unfamiliar RuneSchema modules, the automatic route resolves the item links within the selected container and checks the mesh rig. Unresolved links stay view-only. The progress bar follows packer stages, with percentages weighted by stage and module count. After ZIP verification, **Compare** shows original and converted values side by side. The report uses cooked readback and highlights differences, including expected changes such as new morphs. Select a piece or switch between Female and Male. `comparison.json` sits alongside the ZIP for local review. Runtime appearance and physics still need in-game testing.

The scanner reads RuneSchema JSON and JSONC asset definitions in ZIP archives and module folders. Folder inventories are read-only outside the dedicated single-piece routes. For the TikoMods batch recipe in PowerShell, pass an array of exact inventory IDs to `-SelectedIds` to restrict the export. Omitting this argument selects all compatible items. Use `-RigidIds` with the selected chest or leg IDs that should retain their original weights. The per-item choices are recorded in `manifest.json` under `JiggleByItem`. Batch writing checks each supported module's runtime file hashes and internal paths independently of the outer ZIP layout. The reader checks the source ZIP hash again during conversion. The writer preserves the neutral vertices, triangle order, skeleton references, masks and material slot order, adds morph data and optionally transfers motion weights. The JBM shader route writes separate packages under `/Game/JBM/` and rebuilds IoStore using retoc. This is a cooked mesh rewrite. The morph-ready parent reuses existing textures and may alter metal tints, surface highlights or ghost translucency. Check these effects, clipping and chest motion in game. Multi-LOD meshes and Chaos Cloth are outside this adapter.

Use `./Pack-Batch.ps1 -ZipPath $zip -Mode MeshOnly -WithInstalledMods` for the four offline mount checks, or select `Standalone` for the JBM shader or `AddOn` for additional items. The mesh-only writer keeps its working JBM packages under the job folder. The final archive contains only the original module layout plus notices and the install report. Each `swap.json` records the source chunk count, unchanged count and the IDs and hashes of every replaced mesh. An unexpected path, new package ID or changed non-mesh chunk fails packaging. Test the resulting ZIP with `./tests/Batch.ps1 -ZipPath $zip -Job $job`. The job manifest records the inventory, selected items, runtime hashes and package checks. The desktop automatically checks both base storefronts without requiring JBM installed.

### Licenses and notices

**Original mod page** accepts an optional full HTTPS Nexus Mods or CurseForge mod page link. The local converter writes this attribution and the supplied [JBM Nexus page](https://www.nexusmods.com/games/runescapedragonwilds/mods/993) into each exported module's JBM-CONVERSION.txt. The approved J4S license stays unchanged. No network request is made.

After dropping a supported mod, choose **Licenses**. Check the list of original documents. Use **Add license .txt** or drop a local text file on the window. Replace or remove that attachment before converting. A new mod clears the attachment. No files are uploaded.

The converter scans the selected module, shared Tiko documents and common archive notice locations. It recognizes common names such as LICENSE, COPYING, NOTICE, credits, permissions, README and legal folders, plus common rights statements in text and Markdown. For loose containers, keep the mod in its own folder. In shared download locations only matching names are considered. Use the original ZIP for the best coverage. Check the author's page and other terms yourself. Scanning cannot reliably find terms inside cooked assets, images, nested archives or external links.

Every runtime root gets the unchanged approved `license-jonesing4space.txt` and a `JBM-CONVERSION.txt` attribution and document index. Original documents keep their exact bytes under `Notices/Original/`, with numbered safe filenames. The optional UTF-8 or BOM-marked text license goes in `Notices/Modder/license.txt`. A change to the reviewed files before packaging stops the export. Each packer checks the output ZIP hashes. Limits are 64 documents, 2 MiB per file and 16 MiB of inspected text and documents combined.

Both packers accept `-LicenseTxt 'F:\Mods\My terms.txt'`. New Steel proofs remember the local source location outside the runtime. For older proofs supply `-NoticeSource` pointing to the original mod. Run `./tests/Notices.ps1` after building to check the notice pipeline.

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

Each run prints its own directory in `.work/Steam` or `.work/GamePass`. The input is opened read-only. No scripts from the mod are invoked. The raw container scan checks stock wearable-to-mesh links for overrides and retains a labelled name hint for unmatched armour candidates. Other meshes are outside coverage. Folder mode scans immediate trios independently. Encrypted, incomplete, partitioned and legacy PAK-only inputs are unsupported. Unrecognised layouts may be missed. The exact Steel trio is hash-checked before fitting and after export.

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

Drop a permitted TikoMods 1.0.0 ZIP or its complete `TikoOSRS_FighterTorso` folder on **Fighter Converter.cmd** and choose a mode. The launcher needs PowerShell 7 on PATH and the built reader. It prints the ZIP path and leaves the install alone. Both modes need the local retoc and reader prerequisites, Female.npz, FemaleUV.bin and Male.npz. Both modes use the project-owned morph material payload M_JBM_RBBB.uexp in private/Steel56 and the private Motion-v1.bin profile. Run the author reader with `--capture-motion` against verified local Steam JBM overrides to generate the profile under private. It carries seven joint poses, parent names and weights for each body in the existing fit reference order. The portable build includes the profile. Set `JAC_JIGGLE=0` for rigid command-line conversions and clear it or use `1` for motion.

| Choice | Keep installed | Result |
| --- | --- | --- |
| 1 • Add-on (default) | Original module and JACFighter | A second test item with local morph materials referring to original textures, masks and icon |
| 2 • Standalone | JACFighterStandalone only | Replacement with the original Fighter Torso identity and recipe, two converted meshes, two wearable records and thirteen local material and texture packages |

Use the same choices from PowerShell. A single trio member also works for AddOn. Standalone needs the item and recipe in the original module layout, so supply the full folder or ZIP.

```powershell
./Pack-Fighter.ps1 -TrioMember 'F:\Mods\TikoMods.zip' -Mode Standalone -WithInstalledMods
./Pack-Fighter.ps1 -TrioMember 'F:\Mods\TikoOSRS_FighterTorso' -Mode AddOn -WithInstalledMods
./tests/Fighter.ps1 -Job '<printed F: job directory>'
```

Each fresh job in .work/Fighter contains a stage, ownership check, ZIP, manifest and client reports. Both stock storefronts are checked. Use -WithInstalledMods to run the additional two JBM checks required by the regression script. See [Test-Fighter.md](Test-Fighter.md) for the different install layouts. Keep both outputs private.

The standalone packer uses the pinned Steam global metadata and retoc to recover only the thirteen required non-mesh packages. It changes their package references to /Game/JBM/JACFit/v1/ and rebuilds the Zen tables. The converter preserves the texture and instance exports and eight bulk streams byte for byte. It replaces the shader parent with the project-owned morph-compatible material and checks its engine imports. The parent uses base colour and normal maps. The original packed ORM maps remain referenced but this parent uses scalar metallic and roughness instead, so surface response may differ. The original is open in a separate comparison provider and cannot satisfy runtime dependencies. The two editions share the converted mesh paths. Install one edition at a time.

The UE 5.6 writer preserves neutral positions, topology, UVs, slot order and wearable settings. With motion enabled, both chests gain three extra joints and an adjusted four-influence skin blend. Unmatched joints are expected to inherit the spine pose on vanilla. This needs runtime validation. The female fit uses body UV correspondence to generate a fixed target, then transfers sliders at the fitted positions. The male fit transfers sliders directly. Readback checks the original buffers, resolved references, decoded deltas, mask intersections and a three-slider combination. No body or head is included.

Only the two pinned meshes are supported. The writer rejects changed inputs before using fixed offsets. Do not apply this layout to other mods, streamed LODs, Chaos Cloth, different exports or a different game build.
