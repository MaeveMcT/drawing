# Live board recipes for agents

Follow [inspect → apply → verify](live-board-agent-guide.md) for each recipe. Run the drawing recipes independently on an opted-in scratch board. On a populated board, agree on placement, check for existing objects in the footprint, and translate every point, text anchor, and named region together. A move's `by` is a delta, not a position to translate.

From the repository root, with `DRAW_APP_BOARD_SOCKET` set and `jq` installed:

```sh
board() { cargo run --locked --quiet -- board "$@"; }
```

## Draw a box-and-arrow flow

```sh
revision=$(board inspect | jq -er 'select(.status == "board") | .revision') &&
board apply --revision "$revision" < docs/examples/request-flow.json
```

The [flow batch](examples/request-flow.json) repeats each box's first point to close its outline. The connector is a two-point shaft and a three-point arrowhead. Leave a gap at each end so the arrowhead doesn't touch the box. These are separate strokes, not anchors that follow the boxes. Verify two labels (`Request`, `Response`) and four strokes (two boxes, shaft, head).

## Sketch review marks and style labels

```sh
revision=$(board inspect | jq -er 'select(.status == "board") | .revision') &&
board apply --revision "$revision" < docs/examples/review-marks.json
```

The [review batch](examples/review-marks.json) uses a three-point check mark, a sampled closed loop around a note, and a broad translucent underline. Live-board strokes are polylines: two points make a line, three can make a bend, and more points along a curve make a smoother-looking outline. To draw a regular oval, sample `[cx + rx*cos(t), cy + ry*sin(t)]` around one turn, then repeat the first point. Each `add_stroke` is one movable object, so put points that should travel together in the same path.

The socket takes geometry, not a tool name or mouse gesture. For hand-drawn ink, ask the user to use **Q** (freehand) or **F** (cycle line, arrow, box, oval, freehand). The tool dock swatch and size controls set the brush color and width. Inspect the resulting strokes before editing them over the socket.

`width` and `size` are in world units. In this example the title is 32 and the notes are 22; the mark widths are 6, 3, and 9. `color` takes `[red, green, blue, alpha]` bytes: `255` alpha is opaque, `96` is translucent. Check `context.background_rgba` for contrast before reusing this light-background palette. Verify three labels and three strokes; `board inspect --id ID` shows `details.size` or `details.width`, and `details.rgba` for either kind.

**Change the font in the UI.** Socket-created labels use IBM Plex Sans; there is no `font` field on `add_text` and `set_text` only changes the words. For a Serif heading, ask the user to press **T**, click `Review notes`, choose **IBM Plex Serif** from the dock's font dropdown, then press **Enter** to commit. Inspect the same ID to verify `details.font`. The dock also offers Pixel and IBM Plex Mono. In the text draft the user can change color with the dock swatch or size by scrolling before committing.

## Generate a chart from data

Generate points from data when spacing or scale matters more than hand-placed coordinates. Here each count is 8 world units wide, all bars start at the same x, and each row is 44 units apart. The bars are two-point strokes; the labels include the values so color isn't the only cue.

```sh
revision=$(board inspect | jq -er 'select(.status == "board") | .revision') &&
edits=$(jq -cn '
  [{name:"Open", count:12}, {name:"In review", count:7}, {name:"Done", count:18}]
  | to_entries
  | [ .[] | (.key * 44 - 50) as $y | .value
      | {op:"add_text", at:[-220,($y - 10)], text:"\(.name): \(.count)", size:20},
        {op:"add_stroke", points:[[-40,$y],[(-40 + .count * 8),$y]],
         width:14, color:[15,98,254,255]} ]') &&
printf '%s\n' "$edits" | board apply --revision "$revision"
```

Verify three labels and three bars. `Done: 18` should have the longest bar (144 units end to end by its two points); `In review: 7` should have the shortest (56 units). For larger diagrams, respect the [batch limits](live-board-agent-guide.md#edit-reference) and make each batch a coherent, independently undoable edit.

## Group a box and label, then move and rename them

1. Start with the flow. Ask the user to press **G**, drag a selection around only the `Request` outline and label, then use **Group selection** (**Ctrl/Cmd+G** by default). The socket can't create or dissolve groups; **Ungroup selection** (**Ctrl/Cmd+Shift+G**) is also a UI command.
2. Inspect the selection. Verify there are exactly two objects, the outline and the `Request` label, with the same non-null `group`. Use the label's **object ID** for both edits. On another drawing, check there is room for the moved group first.
3. Send one `move` for the group and one `set_text` for the label. Moving each member separately would apply the delta more than once.

```sh
before=$(board inspect --selection) &&
revision=$(printf '%s\n' "$before" | jq -er 'select(.status == "board") | .revision') &&
id=$(printf '%s\n' "$before" | jq -er '
  .objects | select(length == 2 and .[0].group != null and .[0].group == .[1].group)
  | .[] | select(.kind == "text" and .text == "Request") | .id') &&
edits=$(jq -cn --arg id "$id" '[
  {op:"move", id:$id, by:[-80,0]},
  {op:"set_text", id:$id, text:"New request"}
]') &&
printf '%s\n' "$edits" | board apply --revision "$revision"
```

Inspect the selection again. Both members should be 80 units left, their y positions unchanged, with the same group ID and only the label renamed. The connector stays put because it wasn't grouped. In a real layout change, plan the connector update too. A `delete` against either member would remove the whole group; inspect group membership before deleting anything.

## Record context and name an area

On a new board, use `set_metadata` to record what the drawing is for. For example, this gives the flow a title, a ticket reference, and a rectangle large enough for the original and moved layouts above:

```json
[{"op":"set_metadata","metadata":{
  "title":"PROJ-123: Retry flow",
  "purpose":"Decide which failures we should retry",
  "links":[{"label":"Ticket","url":"https://jira.example.com/browse/PROJ-123"}],
  "regions":[{"name":"Proposed flow","summary":"Current candidate",
              "bounds":{"x":-400,"y":-70,"width":720,"height":140}}]
}}]
```

On an existing board, start with the inspected metadata so a region edit doesn't erase the title, purpose, links, or other regions. This adds or replaces just the named region in the example:

```sh
before=$(board inspect) &&
revision=$(printf '%s\n' "$before" | jq -er 'select(.status == "board") | .revision') &&
edits=$(printf '%s\n' "$before" | jq -ec '
  {name:"Proposed flow", summary:"Current candidate",
   bounds:{x:-400,y:-70,width:720,height:140}} as $region
  | .context.metadata
  | .regions |= (map(select(.name != $region.name)) + [$region])
  | [{op:"set_metadata", metadata:.}]') &&
printf '%s\n' "$edits" | board apply --revision "$revision"
```

Run `board inspect --region 'Proposed flow'`. Check the metadata and that the named area returns the flow's objects. Regions stay in world coordinates when objects move. If a moved object should still appear in the region query, update the rectangle explicitly.
