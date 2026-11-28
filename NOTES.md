# Notes

## Placeholder

- **The icon is a placeholder.** `packaging/icons/com.aliasproject.view.svg` is a
  framed landscape in Gannet's icon colours, drawn to have something installed. It needs
  the real one.

## How the targets were measured

- `make startup` runs `bench/startup.py` in a throwaway container with headless sway
  1920x1080 on pixman, the brief's 24 MP JPEG (`magick -size 6000x4000 plasma:fractal
  -quality 92`) and its `heif-enc` conversion, each viewer three times, each picture
  alone in its folder. "Window shown" is spawn to sway's tree listing the window (sway
  lists it on the first committed buffer); Alias View also stamps that moment itself
  with `ALIAS_VIEW_STAMP=1`, and says whether the picture was in that frame. RSS is
  VmRSS at 1 s; CPU is user plus system from `wait4` after a kill at 1 s, so it counts
  every thread and the HEIC helper.
- The idle check (`bench/idle.py`) counts every thread's trips onto a CPU over 5 s,
  with and without a session bus.
- The machine running these is a desktop with other work going on, so single runs
  wobble by a few milliseconds.

## Decided (ALI-2314, 2026-11-27)

1. **Floating on Hyprland:** yes, with an aliasOS window rule (`float` and `center` for
   `com.aliasproject.view`), added when Alias View becomes the default (ALI-2317).
2. **Wrap around at the ends:** yes. A press of Next on the last picture goes to the
   first and says so; a held key stops at the end.
3. **The window keeps its size between pictures:** kept.
4. **Live theme changes:** yes. The theme folder is watched with inotify, as Gannet
   does, and the viewer recolours with no restart and no idle wakeups.
5. **Trash on other disks:** yes. A file on another disk goes to that disk's own Trash,
   as Gannet does.
6. **Faster progressive JPEGs:** not yet. Measure how common they are under ALI-2316
   first.
7. **Making it the default:** its own ticket, ALI-2317.
8. **Memory for big JPEG XL, AVIF and GIF:** fine for now; revisit before 1.0 for
   Linux (ALI-2305).
9. **Copy offers the file too:** yes, as `text/uri-list`, after the picture types.
10. **Touchpad scrolling pans when zoomed:** kept.
11. **Smallest window of 560x420:** kept.
12. **HEIC orientation follows HEIF, not EXIF:** kept.
13. **A design token file:** yes, under ALI-2315.
14. **`.svgz`:** opens, with its text.
