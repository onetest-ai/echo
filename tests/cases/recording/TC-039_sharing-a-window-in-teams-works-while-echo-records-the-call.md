---
id: TC-039
title: Sharing a window in Teams starts every time while Echo records the call and reads its window
priority: high
type: functional
requirements: [F-REC-24, F-REC-10]
module: recording
run: person
platform: macos
tags: [recording, teams, screen-share, live-check]
---

# TC-039: Sharing a window in Teams works while Echo records

**Module:** Recording | **Priority:** High | **Type:** Functional

## Preconditions
- Echo (this build) running as the user's app; Microphone, System Audio Recording, Accessibility and Screen Recording granted to it
- Settings → Recording: "Read the Teams window", "Follow Teams' mute" and shared screens (frames) on; new Teams in English, restarted after Echo started (so Teams carries only the flags this build sets)
- A Teams test meeting ("Meet now") with no one else, or with a second device joined; two ordinary windows open to share (a text editor, a browser window)

## Steps

| # | Action | Expected Result |
|---|--------|----------------|
| 1 | Start the meeting; Record this call | The pill shows a recording; within 10 s the call's `ui.jsonl` grows; muting in Teams shows `mic_muted` in `app.log`, unmuting `mic_unmuted` |
| 2 | Share → Window → the editor; wait until it shows as shared; Stop sharing. Repeat 10 times, alternating the two windows | Each share starts: "You're sharing a window", never "Couldn't share your content"; `app.log` has "teams call window: gone, reads held off" at the picks |
| 3 | Share → Screen; wait until shared; Stop sharing. Repeat 5 times | Each share starts |
| 4 | Mute in Teams; Share → Window; unmute at once and talk for 10 s; Stop sharing | The share starts; the words said while sharing are in the call's mic track (a mute Echo can't see during the hold is not trusted: `mic_unmuted` "mute state unknown" may show) |
| 5 | Unmute, then mute and unmute in Teams once more, 40 s after the last share | `mic_unmuted` / `mic_muted` / `mic_unmuted` follow (the reads came back after the hold) |
| 6 | Leave the meeting | The recording stops; `speaking.jsonl` and `ui.jsonl` have lines after the shares too |

## Expected Final State
Every share started while the call was recorded; Echo's reading of Teams paused around each share and came back.

## Teardown
- Delete the test call in Calls.

## Notes
- Written from the feature's text (F-REC-24). Found by the user (#934): on an idle M4 Max, two window shares in one recorded call failed ("Couldn't share your content"), each right after the pick, while Echo read Teams' window every few seconds; a retry worked. Not #903 (no load).
- The hold ends 30 s after a pick: one hold per pick even with frames on (both readers watch the call window).
- Windows: Echo holds off when the call window closes during a pick; whether Teams on Windows closes it is unverified — run the same steps there.
- Before the fix the failure was intermittent (2 of 4 shares in that call), so 10 window shares are the minimum to call it fixed.
- Unit checks: `ax::tests::the_share_tray_or_its_button_tooltip_holds_reads_off_and_a_call_window_alone_does_not`, `ax::tests::a_hold_off_leaves_teams_alone_for_a_while_then_ends`.
