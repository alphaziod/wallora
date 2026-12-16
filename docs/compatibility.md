# Compatibility list

[Français](compatibility.fr.md)

[`compatibility.tsv`](compatibility.tsv) says which Workshop wallpapers Wallora plays and how
well. One line per wallpaper, columns separated by tabs:

| Column | Meaning |
| --- | --- |
| Workshop id | The number in the wallpaper's Workshop address. |
| Title | The wallpaper's title on the Workshop. |
| Type | `scene`, `video` or `web`. |
| Status | `good`: looks like in Wallpaper Engine. `issues`: plays, with visible differences (say which in the note). `renders`: drawn without error by the automatic check, not looked at yet. `fails`: does not play. |
| Preview difference | Automatic score against the wallpaper's own preview, lower is closer. Animated wallpapers and previews made from another frame score high even when they look right: it is a hint, not a grade. |
| Checked | Date of the check (YYYY-MM-DD). |
| Source | `auto` (Wallora's snapshot check) or `report` (someone looked at it). |
| Note | What differs, the desktop, the graphics card. |

The first entries are Wallora's test base (`tools/test-base.tsv`), checked automatically on
2026-12-11: all 199 scenes are drawn without error. The lines checked on 2026-12-16 come from
`tools/preview-check.sh`, which draws each wallpaper and compares its preview with the drawing
and with every picture of its package, at several crops. Their note says when the preview is not
in the package at all (a composite, another moment of an animation): the score then says nothing
about the drawing. For a video, the score compares the drawing with the video's own frame at the
same moment, since its preview is often another moment of the clip.

```
tools/preview-check.sh --assets PATH_TO_WALLPAPER_ENGINE_ASSETS WALLPAPER_DIR... > out.tsv
```

## Adding or fixing a line

Open a pull request that changes the wallpaper's line, or adds one, keeping the lines sorted by
Workshop id. A report from someone who watched the wallpaper replaces an `auto` line: set the
source to `report` and say what you saw in the note. Only wallpapers rated « Everyone » on the
Workshop go in this list.
