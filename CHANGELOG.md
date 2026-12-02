# Changelog

## 0.1.4 (2026-12-02)

### Added
- **Clip editor**: **Edit** on a clip, or **Edit {n}** on several selected clips, opens them in the new **Editor** tab of the main window, with a video preview and a timeline. Your project stays open when you switch to another tab. This replaces the old Start/End trim fields.
  - **Cut and join**: split (`S`), remove (`Del`), trim to the playhead (`I` / `O`), keep only one piece (`Shift+Del`) and reorder pieces (`Alt+←/→` or drag). Playback runs across pieces.
  - **Navigation and undo**: undo and redo with `Ctrl+Z` / `Ctrl+Y`. Step frame by frame, jump between cuts with `↑`/`↓`, shuttle with `J`/`K`/`L`, and zoom the timeline. Press `?` for all shortcuts.
  - **Audio tracks**: each track (Mix, Microphone, Game…) has its own mute, volume and level meter, heard live in the preview. The timeline shows a waveform.
  - **Multitrack editing**: every audio track has its own lane on the timeline. Click a clip on a lane (or press `1`–`9`) to cut just that track with `S`, mute it with `M`, delete it with `Del` or change its volume. `M` with no clip picked mutes the whole piece. These edits are heard in the preview, can be undone, and use the Exact export. The **Tracks** button hides the lanes.
  - **Smooth scrubbing**: the preview keeps up while you drag the playhead or a trim edge.
  - **Fast export** joins clips without re-encoding when they were recorded with the same settings, and shows how far before each cut it will start.
  - **Exact export** cuts on the exact frame with your GPU encoder, in H.264, HEVC or AV1, with a size and quality choice. You can keep the tracks separate or mix them to one track for sites like Discord. It shows a size estimate and progress, and can be cancelled.
  - **Export presets**: pick **Under 20 MB** (Discord, free accounts), 25, 50 or 100 MB and the export chooses the bitrate and, if needed, a smaller frame size to fit; or **Share · 1080p**, **Small · 720p** or **Best quality**. **Browse…** chooses the export folder, and a toast with **Show in folder** appears when the file is saved.
  - **Right-click menus** on tracks, audio clips, pieces, the timeline and the preview, and a toolbar with icons plus jump to the start or end and to the previous or next cut.
  - In the library, an **Edited** filter, a **sort** menu (newest, oldest, name, largest) and an **edited** tag on files made in the editor.
  - Your last edit is restored when you reopen the editor. Edited files are saved beside the original as `…_edit.mp4`/`.mkv`, and the storage limit never deletes them.

### Changed
- **Window size**: SuiCap opens at 1400 × 875 and keeps a 16:10 shape when you resize it, down to 1280 × 800.
- **Cleaner Settings**: Removed filler descriptions that only repeated their labels (Monitor, Corner, Size, Distance from the edge, Colors, Support the developer) and the Audio page subtitle.
- **New file per app is now opt-in**: "Split when app switches" is now **New file when app switches** and is off by default, including for existing settings.

### Fixed
- **Recordings stay in one file**: Switching apps or leaving a full-screen game no longer cuts a recording into several files. With **Wait for game or app** on, the recording pauses while the target is away and resumes in the same file.
- A capture restart (for example after a graphics reset) now continues the same file when the video format is unchanged.

## 0.1.3 (2026-11-16)

### Added
- **Known-games list**: SuiCap now ships a built-in list of about 10,000 game programs (from Discord's public detectable-games list). Any of them that plays sound is sent to the **Game** audio track unless you already placed it elsewhere.
- **Turn replay on or off shortcut** (default `Ctrl+Alt+F4`).
- **Pause or resume recording** now has a default shortcut (`Ctrl+Alt+F5`).

### Changed
- **Grouped shortcuts**: Settings lists shortcuts under Replay clips, Capture & recording and Screenshots.
- **Resolution picker** in Video settings is now a one-row selector (Native, 720p, 1080p, 1440p, 4K) instead of a dropdown.
- **Automatic Game audio routing**: Detected games are now added automatically to the **Game** audio track by default (while other unlisted apps playing sound continue to be parked under **Not recorded**).
- **Instant clip & screenshot feedback**: Saving a clip or taking a screenshot now plays the chime and flashes the recording badge immediately when triggered, before writing the file finishes.

## 0.1.2 (2026-11-15)

### Added
- **Continuous recording mode** alongside Replay on the dashboard, saving directly to disk until stopped. Includes automatic gapless segment splitting by time (5 to 240 minutes) or file size (500 MB to 10 GB), maximum session length, pause and resume (manual or automatic while idle), manual segment splitting, waiting for the chosen game or application before recording, automatic split when switching applications, minimum free disk space protection, and an option to keep the replay buffer active at the same time.
- **Live video preview** above the Video panel showing how the selected source (Display, Application, or Auto) will frame inside the chosen output resolution, including letterboxing, fallback status, an optional corner badge overlay preview, and live/refresh controls.
- **Storage tab in Settings** to select, open, or reset both the **Clips folder** and the **Temp folder** (used for in-progress recordings and MP4 remuxing), choose `MP4` or `MKV`, and adjust the library storage limit and minimum free disk space reserve.
- **Continuous recording shortcuts and tray controls** to start or stop recording (default `Ctrl+Alt+F6`), pause or resume, and split segments from the tray menu or dashboard.
- **Recording badge lifecycle flashes** showing distinct icons and messages when a recording starts, pauses, resumes, splits into a new segment, finishes saving, or stops due to a limit.
- **Color-coded format tags** (`MP4`, `MKV`, `PNG`) on clip and screenshot cards in the Clips library.

### Fixed
- Interrupted or orphaned temporary recording files left behind by a crash or forced shutdown are now cleaned up automatically when SuiCap launches.

## 0.1.1 (2026-11-15)

### Added
- Recording badge on the monitor being captured, in any corner (default bottom-right), hidden from the recording. It shows while replay is on or you record, with a live preview in settings, a timer, a label with your own text, icon presets or your own image, and size, opacity, edge distance and color controls.
- Clip size tile on the Replay card: the most a clip of the whole buffer can weigh with your current settings.
- Apps that play sound and sit on no list are parked under Not recorded automatically (switch in the audio settings). Apps you remove by hand stay removed.
- Codecs your GPU cannot encode are greyed out, with a note naming the GPU.
- Styled tooltips across the app.

### Changed
- Game detection now finds games in exclusive, borderless and windowed fullscreen, and games Windows knows about even when they run in a window. Ordinary maximised apps are no longer mistaken for games.
- With an empty Game list, the Game track now follows the game while replay runs, so a game started after replay was turned on is recorded too. The detected game shows in the Game column.
- Listed apps (Spotify, Chrome and so on) only show in a track while they play sound; the rest stay hidden until they do.
- Moving apps between tracks, parking or releasing them, and muting or unmuting a track now take effect within about a second while recording, with no restart and no cleared buffer. The app's sound resumes on its new track.
- Quitting from the tray now closes every window and the tray icon at once and never leaves a SuiCap process behind.

### Fixed
- The tray menu now opens when the settings window is closed, and no longer shows shadow lines around its border.
- The app no longer occasionally closes while replay is on (often around saving a clip) when some audio reaches it late.
- A game that was already running full screen when SuiCap started is now detected, even with the SuiCap window in front of it.
- Display recording no longer stays frozen after a game switches into or out of exclusive fullscreen or changes the display mode.
- Turning replay on while an exclusive full-screen game holds the screen no longer fails; recording starts and picks up the game's picture as soon as it is available.
- Codec buttons keep an equal size.

## 0.1.0 (2026-11-14)

### Added
- Replay buffer that keeps the last 10 seconds to 10 minutes of your screen and audio in memory.
- Shortcuts to save the last 15, 30 or 60 seconds or the whole buffer, working in full-screen games (default Ctrl+Alt+F9 to F12).
- Clips are saved in a folder per game, with a chime, on-screen badge flash, and a Windows notification when a clip or screenshot is ready.
- Tray icon that shows whether replay is on; right-click opens a menu to save clips, turn replay on or off, open the clips folder, open settings or quit.
- Settings window with sidebar navigation, video presets (Compatible, Balanced, High, Custom), resolution tags (`720p`, `1080p`, `1440p`, `4K`), monitor or application capture, mouse pointer, buffer length, MP4 or MKV, clips folder, audio sources, shortcuts, and light or dark theme.
- Separate audio tracks for microphone, game (with automatic captured-game detection), voice chat and music, plus a mixed track that plays by default.
- Option to start with Windows in the tray and to turn replay on at start.
- Clips page: thumbnails, multi-select and batch delete to the Recycle Bin, lossless trim (saved as a new copy, the original is kept), and an optional storage limit that removes the oldest clips.
- Screenshot button and shortcut (default Ctrl+Alt+F8) that saves a PNG of the screen next to your clips with instant sound and badge feedback.
- About page with developer and support links, and an Updates page that checks GitHub releases on app launch, verifies each installer against its checksum, and can install automatically while you are away (default: notify only).
