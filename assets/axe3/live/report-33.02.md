# Axe-Fx III live definitions (33.02) vs catalog (32.6)

Families compared: 41. Params new on device: 18. Gone from device: 1. Changed: 19.

Catalog families not walked (no records in blocks walked): FC, IRPLAYER, MIDIBLOCK, RTA, TONEMATCH

Not compared: catalog ids above 127 (the read-only walk stops there) and special table ids (>= 0xFF00, not param-addressable): 258 ids. Typecode-82 knobs (fixed 0..10 display) are not range-compared.

| Family | block | device params | new | gone | changed |
|---|---|---|---|---|---|
| CABINET | 62 | 106 | 0 | 0 | 8 |
| CHORUS | 78 | 32 | 0 | 0 | 0 |
| COMP | 46 | 37 | 0 | 0 | 0 |
| CONTROLLERS | 2 | 128 | 0 | 0 | 0 |
| CROSSOVER | 142 | 15 | 0 | 0 | 0 |
| DELAY | 70 | 89 | 0 | 0 | 0 |
| DISTORT | 58 | 128 | 0 | 0 | 1 |
| ENHANCER | 122 | 12 | 0 | 0 | 0 |
| FDBKRET | 186 | 6 | 0 | 0 | 0 |
| FDBKSEND | 182 | 2 | 0 | 0 | 0 |
| FILTER | 114 | 42 | 5 | 0 | 1 |
| FLANGER | 82 | 33 | 0 | 0 | 0 |
| FORMANT | 98 | 12 | 0 | 0 | 0 |
| FUZZ | 118 | 44 | 0 | 0 | 3 |
| GATE | 146 | 19 | 0 | 0 | 0 |
| GEQ | 50 | 20 | 0 | 0 | 0 |
| GLOBAL | 1 | 128 | 10 | 0 | 1 |
| INPUT | 37 | 10 | 0 | 0 | 0 |
| IRCAPTURE | 36 | 3 | 0 | 1 | 0 |
| LOOPER | 166 | 24 | 0 | 0 | 1 |
| MEGATAP | 138 | 35 | 0 | 0 | 0 |
| MIXER | 126 | 23 | 0 | 0 | 0 |
| MOD | 3 | 25 | 0 | 0 | 1 |
| MULTICOMP | 154 | 37 | 0 | 0 | 0 |
| MULTIPLEXER | 191 | 7 | 0 | 0 | 1 |
| MULTITAP | 74 | 121 | 0 | 0 | 0 |
| OUTPUT | 42 | 26 | 0 | 0 | 0 |
| PEQ | 54 | 33 | 0 | 0 | 0 |
| PHASER | 90 | 36 | 1 | 0 | 1 |
| PITCH | 110 | 116 | 2 | 0 | 0 |
| PLEX | 178 | 96 | 0 | 0 | 0 |
| RESONATOR | 162 | 40 | 0 | 0 | 0 |
| REVERB | 66 | 71 | 0 | 0 | 1 |
| RINGMOD | 150 | 13 | 0 | 0 | 0 |
| ROTARY | 86 | 21 | 0 | 0 | 0 |
| SYNTH | 130 | 42 | 0 | 0 | 0 |
| TENTAP | 158 | 48 | 0 | 0 | 0 |
| TREMOLO | 106 | 22 | 0 | 0 | 0 |
| VOCODER | 134 | 67 | 0 | 0 | 0 |
| VOLUME | 102 | 15 | 0 | 0 | 0 |
| WAH | 94 | 25 | 0 | 0 | 0 |

## CABINET (block 62, 106 params on device)
- changed #0 CABINET_BANK1: labels 6 -> 6; added ['USER']; removed ['USER 1']
- changed #1 CABINET_BANK2: labels 6 -> 6; added ['USER']; removed ['USER 1']
- changed #2 CABINET_BANK3: labels 6 -> 7; added ['USER', 'USER 3 (FR)']; removed ['USER 1']
- changed #3 CABINET_BANK4: labels 6 -> 7; added ['USER', 'USER 3 (FR)']; removed ['USER 1']
- changed #85 CABINET_DYNACAB_TYPE1: labels 45 -> 58; added ['1x12 BLACK MAGICK', '1x12 BLANKENSHIP', '1x12 BRIT JM T652 PRE-ROLA', '1x12 CITRUS', '1x12 CLASS-A 15W', '1x12 SUHR ACE50', '2x12 CITRUS JR CV30', '2x12 CLASS-A 30W PRE-ROLA']...; removed ['1x12 BLACK MAGIK']
- changed #86 CABINET_DYNACAB_TYPE2: labels 45 -> 58; added ['1x12 BLACK MAGICK', '1x12 BLANKENSHIP', '1x12 BRIT JM T652 PRE-ROLA', '1x12 CITRUS', '1x12 CLASS-A 15W', '1x12 SUHR ACE50', '2x12 CITRUS JR CV30', '2x12 CLASS-A 30W PRE-ROLA']...; removed ['1x12 BLACK MAGIK']
- changed #87 CABINET_DYNACAB_TYPE3: labels 45 -> 58; added ['1x12 BLACK MAGICK', '1x12 BLANKENSHIP', '1x12 BRIT JM T652 PRE-ROLA', '1x12 CITRUS', '1x12 CLASS-A 15W', '1x12 SUHR ACE50', '2x12 CITRUS JR CV30', '2x12 CLASS-A 30W PRE-ROLA']...; removed ['1x12 BLACK MAGIK']
- changed #88 CABINET_DYNACAB_TYPE4: labels 45 -> 58; added ['1x12 BLACK MAGICK', '1x12 BLANKENSHIP', '1x12 BRIT JM T652 PRE-ROLA', '1x12 CITRUS', '1x12 CLASS-A 15W', '1x12 SUHR ACE50', '2x12 CITRUS JR CV30', '2x12 CLASS-A 30W PRE-ROLA']...; removed ['1x12 BLACK MAGIK']

## DISTORT (block 58, 128 params on device)
- changed #7 DISTORT_LPFREQ: typecode 576 -> 0; range 400..40000 -> 0..1

## FILTER (block 114, 42 params on device)
- new #37: tc 1329, 0..1 %
- new #38: tc 1329, 0..1 %
- new #39: tc 16, enum ['2-POLE', '4-POLE']
- new #40: tc 1329, 0..1 %
- new #41: tc 16, enum ['Low-Pass', 'Band-Pass']
- changed #0 FILTER_TYPE: labels 18 -> 20; added ['Ladder Filter', 'Touch-Ladder']

## FUZZ (block 118, 44 params on device)
- changed #0 FUZZ_TYPE: labels 87 -> 87; added ['Suhr Riot Ge (L)', 'Suhr Riot LED (R)']; removed ['Suhr Riot Ge (R)', 'Suhr Riot LED (L)']
- changed #32 FUZZ_PDTYPE: labels 22 -> 25; added ['FET+BAT41', 'BAT41+1N34A+FET', 'FET+1N34A']
- changed #34 FUZZ_NDTYPE: labels 22 -> 25; added ['FET+BAT41', 'BAT41+1N34A+FET', 'FET+1N34A']

## GLOBAL (block 1, 128 params on device)
- new #0: tc 16, 24..250 
- new #65: tc 1329, 0..1 %
- new #74: tc 16, enum ['CONTINUOUS', 'MOMENTARY', 'LATCHING']
- new #75: tc 16, enum ['CONTINUOUS', 'MOMENTARY', 'LATCHING']
- new #76: tc 48, 0..0.3 
- new #77: tc 48, 0..0.3 
- new #78: tc 48, 0.7..1 
- new #79: tc 48, 0.7..1 
- new #98: tc 16, 0..127 
- new #101: tc 16, 0..511 
- changed #37 GLOBAL_IRCAPTURE_MODE: labels 3 -> 2; removed ['FULL-RES']

## IRCAPTURE (block 36, 3 params on device)
- gone #4 IRCAPTURE_CAB_NAME

## LOOPER (block 166, 24 params on device)
- changed #23 LOOPER_MAXTIME: range 0..240.2987 -> 0.1..229.376

## MOD (block 3, 25 params on device)
- changed #8 MOD_EFFECTID: range 0..205 -> 0..209

## MULTIPLEXER (block 191, 7 params on device)
- changed #2 MULTIPLEXER_LEVEL: typecode 385 -> 353

## PHASER (block 90, 36 params on device)
- new #35: tc 64, 68..680 
- changed #0 PHASER_TYPE: labels 17 -> 18; added ['FAS Vibe II']

## PITCH (block 110, 116 params on device)
- new #114: tc 16, enum ['OFF', 'ON']
- new #115: tc 49, -12..12 

## REVERB (block 66, 71 params on device)
- changed #0 REVERB_TYPE: labels 79 -> 79; added ['Room: Small Room', 'Room: Medium Room', 'Room: Large Room', 'Hall: Small Hall', 'Hall: Medium Hall', 'Hall: Large Hall', 'Chamber: Small Chamber', 'Chamber: Medium Chamber']...; removed ['Small Room', 'Medium Room', 'Large Room', 'Small Hall', 'Medium Hall', 'Large Hall', 'Small Chamber', 'Medium Chamber']...
