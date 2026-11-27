# Notes

## Placeholder

- **The icon is a placeholder.** `packaging/icons/com.aliasproject.Aliasview.svg` is a
  framed landscape in Gannet's icon colours, drawn to have something installed. It needs
  the real one.

## How the targets were measured

- `make startup` runs `bench/startup.py` in a throwaway container with headless sway
  1920x1080 on pixman, the brief's 24 MP JPEG (`magick -size 6000x4000 plasma:fractal
  -quality 92`) and its `heif-enc` conversion, each viewer three times, each picture
  alone in its folder. "Window shown" is spawn to sway's tree listing the window (sway
  lists it on the first committed buffer); aliasview also stamps that moment itself
  with `ALIASVIEW_STAMP=1`, and says whether the picture was in that frame. RSS is
  VmRSS at 1 s; CPU is user plus system from `wait4` after a kill at 1 s, so it counts
  every thread and the HEIC helper.
- The idle check (`bench/idle.py`) counts every thread's trips onto a CPU over 5 s,
  with and without a session bus.
- The machine running these is a desktop with other work going on, so single runs
  wobble by a few milliseconds.

## Questions for Mike

1. **Floating on Hyprland.** The window asks to float the way xdg-shell allows: it maps
   with its minimum and maximum size equal, which sway and Hyprland read as "float
   this", and lifts the limit right after. A window rule in aliasOS
   (`float` and `center` for `com.aliasproject.Aliasview`) would make it certain. Add one?
2. **Wrap around at the ends?** Next on the last picture (and Previous on the first)
   stays put and says "This is the last picture". imv wraps. Which do you want?
3. **The window keeps its size between pictures.** It opens sized to the first picture
   and stays that size; later pictures fit inside it. Resizing per picture makes the
   window jump around. Keep it?
4. **Live theme changes.** Gannet watches the theme folder and recolours when
   `aliasos-theme-apply` runs; aliasview reads the theme when it starts. Watch it too?
5. **Trash on other disks.** As the brief says, Delete uses the home Trash only. A file on
   another disk (a USB stick) isn't moved and the viewer says why. Gannet's
   `$topdir/.Trash-$uid` handling could be borrowed if you want those too.
6. **Progressive JPEGs** go to `jpeg-decoder`, which is single-threaded and holds every
   coefficient: still scaled, but several times slower than the baseline path. Many
   web and some phone JPEGs are progressive. Extending the parallel decoder to
   progressive scans is a real piece of work; worth it?
7. **Making it the default.** Replacing imv as aliasOS's default picture viewer
   (mimeapps, the package list) is an aliasOS change, not part of this repo. Under
   ALI-2258, or a ticket of its own?
8. **Memory for big JPEG XL, AVIF and GIF.** At window size these stay small after
   decoding, but their decoders peak high on a 24 MP picture: JPEG XL about 590 MB
   (jxl-oxide works in 32-bit floats), AVIF about 230 MB in the helper, GIF about
   220 MB. JPEG, HEIC, PNG and BMP peak far lower. Worth chasing, or fine for formats
   rarely seen at that size?
9. **Copy offers PNG at full size, made on paste.** Pasting a 24 MP picture takes about
   half a second while it's encoded; it's also offered as the original file's type
   (image/jpeg and so on), which is instant. Should it offer the file itself
   (`text/uri-list`) too, for pasting into Gannet?
10. **Touchpad scrolling pans when zoomed** rather than zooming; the wheel and pinch
    zoom. Right for you?
11. **Smallest window** is 560x420 logical, so the key list fits at every scale; a tiny
    picture sits centred in it at actual size. OK?
12. **HEIC orientation.** HEIF says a file's `irot`/`imir` boxes are its orientation and
    EXIF's tag is to be ignored, and libheif applies them. A file whose EXIF says
    otherwise shows as HEIF says. Fine?
13. **A design token file?** The house rule is one `design/tokens.json` per app with a
    generator. aliasview's colours come from the aliasOS theme at run time, as Gannet's
    do, and its few sizes are constants in `src/ui.rs`. Gannet has no token file either.
    Add one for both, or leave it while the colours are the theme's?
