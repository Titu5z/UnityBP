<p align="center">
  <img src="assets/banner.png" alt="UnityBP Banner" width="100%" />
</p>

<p align="center">
  <img src="https://img.shields.io/badge/version-v1.0.3-88C0D0?style=flat-square&labelColor=2E3440" alt="Version" />
  <img src="https://img.shields.io/badge/platform-Windows%20x64-81A1C1?style=flat-square&labelColor=2E3440" alt="Platform" />
  <img src="https://img.shields.io/badge/language-Rust-A3BE8C?style=flat-square&labelColor=2E3440" alt="Rust" />
  <img src="https://img.shields.io/badge/theme-Nord-5E81AC?style=flat-square&labelColor=2E3440" alt="Nord Theme" />
  <img src="https://img.shields.io/badge/UI-EN%20%7C%20HU-B48EAD?style=flat-square&labelColor=2E3440" alt="EN | HU" />
  <img src="https://img.shields.io/badge/license-MIT-EBCB8B?style=flat-square&labelColor=2E3440" alt="MIT License" />
</p>

<p align="center">
  <strong>Created by: Titusz&amp;AG &nbsp;·&nbsp; Készítette: Titusz&amp;AG</strong>
</p>

<p align="center">
  <a href="#english-guide">English</a> · <a href="#magyar-útmutató">Magyar</a> · <a href="https://github.com/Titu5z/UnityBP/releases/latest">Latest Release</a>
</p>

---

<a id="english-guide"></a>

## English Guide

**UnityBP** is a minimal, **Nord-themed**, single-executable Rust desktop tool with a 2-bit pixel icon, startup splash popup, built-in **GitHub auto-updater**, and full **English / Hungarian** UI. It inspects standard, unencrypted compiled Unity builds and recovers as much editable content as possible into a clean, Unity Hub–ready project (`Assets/`, `ProjectSettings/`, `Packages/`, `Logs/`).

### Download & Auto-Update
1. Download the standalone **`UnityBP.exe`** from the [Latest Release](https://github.com/Titu5z/UnityBP/releases/latest) (single file, no installer, no external DLLs required).
2. On every startup, **UnityBP** checks GitHub Releases for a newer version in the background (can be toggled off anytime with *"Check updates on startup"*).
3. If an update is available, click **Update & Restart** — UnityBP downloads, verifies the new executable, replaces itself, and restarts automatically.

### Features
- **Textures (`Assets/Textures/*.png`)** — pure-Rust decoder supporting `RGBA32`, `ARGB32`, `BGRA32`, `RGB24`, `Alpha8`, `R8`, `R16`, `RG16`, `RGB565`, `RGBA4444`, `ARGB4444`, `DXT1`, `DXT5`, `BC4`, `BC5`, **`BC7`**, half & float formats across Unity 5–6 (`6000.x`), including `.resS` streaming.
- **Sprite Slicing** — writes `m_Rect`, `m_Pivot`, `m_Border`, and `m_PixelsToUnits` directly into `TextureImporter` `.png.meta` files.
- **3D Meshes (`Assets/Models/`)** — Wavefront **`.obj`** and optional **ASCII FBX 7.4 (`.fbx`)** export (positions, normals, UVs, submeshes, 16/32-bit indices).
- **Audio (`Assets/Audio/`)** — **lossless**, pure-Rust **FSB5 → `.ogg` (Vorbis)** remuxing (161 standard FMOD setup headers built in) and **PCM → `.wav`** extraction.
- **Prefabs (`Assets/Prefabs/*.prefab`)** — hierarchical Unity YAML prefabs linked to recovered `.obj` mesh and `.mat` material GUIDs.
- **Shaders (`Assets/Shaders/*.shader`)** — valid ShaderLab files preserving exact recovered `Properties`.
- **Materials (`Assets/Materials/*.mat`)** — rich YAML materials preserving `m_TexEnvs`, `m_Floats`, `m_Colors`, and shader/texture GUID links.
- **Animations (`Assets/Animations/*.anim` + `*.curves.json`)** — decoded `StreamedClip` / `DenseClip` / `ConstantClip` keyframes and Unity 2017–6000 `GenericBinding` tables.
- **Terrains (`Assets/Terrains/`)** — `TerrainData` 16-bit `_heightmap.raw`, preview `_heightmap.png`, and `.terrain.json`.
- **Scripts (`Assets/Scripts/`)** — Mono ECMA-335 API stubs (or automatic full C# decompilation via locally installed `ilspycmd`); IL2CPP **v24–v35 & Unity 6.6+ v100–v120 (verified on v108)** metadata reports & C# stubs with real field and method names.
- **Complete Unity Project Structure** — 13 `ProjectSettings/*.asset` files, smart `Packages/manifest.json` auto-detected from `*_Data/ScriptingAssemblies.json`, Unity 6–accurate `.meta` importers (`PrefabImporter`, `ShaderImporter`, `NativeFormatImporter`, etc.), recursive `.meta` coverage across all of `Assets/`, empty folder cleanup, `Logs/recovery_log_*.log`, and `RECOVERY_REPORT.md`.

### Building from Source
```powershell
cargo build --release
```
Output executable: `target\release\UnityBP.exe`

### Security & Limitations
- UnityBP **never** bypasses DRM, encryption, obfuscation, or anti-tamper protections. Protected or unrecognized files are cleanly skipped and logged.
- Compiled builds discard editor-only metadata (comments, original Shader Graph nodes, unused assets). For **IL2CPP** builds, C# method bodies are compiled to native C++ and cannot be restored verbatim.

---

<a id="magyar-útmutató"></a>

## Magyar Útmutató

A **UnityBP** egy minimalista, **Nord színsémájú**, egyetlen futtatható `.exe` fájlban működő Rust asztali program 2 bites pixeles ikonnal, indulási felugró ablakkal, beépített **GitHub automatikus frissítővel** és teljes **angol / magyar** felülettel. Szabványos, titkosítatlan lefordított Unity buildekből a lehető legtöbb szerkeszthető elemet állítja vissza tiszta, Unity Hub-ból közvetlenül megnyitható projektmappába (`Assets/`, `ProjectSettings/`, `Packages/`, `Logs/`).

### Letöltés és Automatikus Frissítés
1. Töltsd le az önálló **`UnityBP.exe`** fájlt a [Legújabb kiadás](https://github.com/Titu5z/UnityBP/releases/latest) oldalról (egyetlen fájl, nincs telepítő, nincs külső DLL).
2. A **UnityBP** minden induláskor háttérben ellenőrzi a GitHubon, van-e újabb verzió (bármikor kikapcsolható a *"Frissítések keresése induláskor"* opcióval).
3. Új verzió esetén a **Frissítés és újraindítás** gombra kattintva letölti, ellenőrzi, lecseréli saját magát és automatikusan újraindul.

### Funkciók
- **Textúrák (`Assets/Textures/*.png`)** — tiszta Rust dekóder (`RGBA32`, `ARGB32`, `BGRA32`, `RGB24`, `Alpha8`, `R8`, `R16`, `RG16`, `RGB565`, `RGBA4444`, `ARGB4444`, `DXT1`, `DXT5`, `BC4`, `BC5`, **`BC7`**, half/float formátumok Unity 5–6 `6000.x` verziókig + `.resS`).
- **Sprite szeletelés** — `m_Rect`, `m_Pivot`, `m_Border`, `m_PixelsToUnits` adatok közvetlenül a `.png.meta` `TextureImporter`-be írva.
- **3D Modellek (`Assets/Models/`)** — Wavefront **`.obj`** és opcionális **ASCII FBX 7.4 (`.fbx`)** export (pozíciók, normálok, UV-k, submeshek, 16/32 bites indexek).
- **Hangok (`Assets/Audio/`)** — **veszteségmentes**, tiszta Rust **FSB5 → `.ogg` (Vorbis)** remuxolás (161 szabványos FMOD setup fejléc beépítve) és **PCM → `.wav`** kibontás.
- **Prefabok (`Assets/Prefabs/*.prefab`)** — hierarchikus YAML prefabok a kinyert `.obj` mesh és `.mat` material GUID-okkal összekötve.
- **Shaderek (`Assets/Shaders/*.shader`)** — érvényes ShaderLab fájlok a valódi kinyert `Properties` definíciókkal.
- **Materialok (`Assets/Materials/*.mat`)** — gazdag YAML materialok `m_TexEnvs`, `m_Floats`, `m_Colors` és shader/textúra GUID hivatkozásokkal.
- **Animációk (`Assets/Animations/*.anim` + `*.curves.json`)** — dekódolt `StreamedClip` / `DenseClip` / `ConstantClip` kulcskockák és Unity 2017–6000 `GenericBinding` táblák.
- **Terrain (`Assets/Terrains/`)** — `TerrainData` 16 bites `_heightmap.raw`, előnézeti `_heightmap.png` és `.terrain.json`.
- **Szkriptek (`Assets/Scripts/`)** — Mono ECMA-335 API vázak (vagy automatikus teljes C# visszafordítás helyi `ilspycmd`-vel); IL2CPP **v24–v35 és Unity 6.6+ v100–v120 (tesztelve v108)** metaadat riportok és C# vázak valódi mező- és metódusnevekkel.
- **Teljes Unity projekt szerkezet** — 13 `ProjectSettings/*.asset` fájl, `*_Data/ScriptingAssemblies.json`-ból automatikusan felismert `Packages/manifest.json`, pontos Unity 6 `.meta` importerek (`PrefabImporter`, `ShaderImporter`, `NativeFormatImporter` stb.), teljes rekurzív `.meta` lefedettség az `Assets/` alatt, üres mappák eltávolítása, `Logs/recovery_log_*.log` és `RECOVERY_REPORT.md`.

### Fordítás forrásból
```powershell
cargo build --release
```
Kész futtatható fájl: `target\release\UnityBP.exe`

### Korlátok és biztonság
- A UnityBP **soha** nem kerüli meg a DRM-et, titkosítást vagy védelmet; a védett/ismeretlen fájlokat biztonságosan átugorja és naplózza.
- A lefordított build nem tartalmazza a szerkesztői kommenteket és az eredeti Shader Graph csomópontokat; **IL2CPP** buildeknél a C# függvénytörzsek natív C++ gépi kódra fordulnak.

---

### Attribution
- `src/unity/fsb_vorbis_table.zlib` packs standard FMOD Vorbis setup headers sourced from the MIT/Apache-2.0 licensed [`fsbex`](https://github.com/astral4/fsbex) lookup table.
- Color palette: [Nord Theme](https://www.nordtheme.com/).
- License: [MIT](LICENSE) — © 2026 **Titusz&AG**.
