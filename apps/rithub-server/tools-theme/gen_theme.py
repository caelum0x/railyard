"""Generate Rithub monochrome palette blocks (light + dark) over vars."""
def ramp(prefix, base, toward, steps, pcts):
    return [f"  --color-{prefix}-{i+1}: color-mix(in srgb, {base} {p}%, {toward});" for i,p in enumerate(pcts)]

def palette(m):
    ink, paper = m['ink'], m['paper']
    L = []
    L += [f"  --color-primary: {m['primary']};",
          f"  --color-primary-contrast: {m['contrast']};",
          f"  --color-primary-hover: color-mix(in srgb, {m['primary']} 86%, {m['contrast']});",
          f"  --color-primary-active: color-mix(in srgb, {m['primary']} 76%, {m['contrast']});"]
    L += [l.replace('--color-primary-', '--color-primary-dark-') for l in ramp('primary', m['primary'], m['dark_to'], 7, [88,76,64,52,40,28,16])]
    L += [l.replace('--color-primary-', '--color-primary-light-') for l in ramp('primary', m['primary'], m['light_to'], 7, [80,64,48,34,22,12,6])]
    for a in range(10,100,10):
        L.append(f"  --color-primary-alpha-{a}: color-mix(in srgb, {m['primary']} {a}%, transparent);")
    sec = m['secondary']
    L.append(f"  --color-secondary: {sec};")
    for i,p in enumerate([94,86,74,62,54,46,38,30,22,16,10,5,0]):
        L.append(f"  --color-secondary-dark-{i+1}: color-mix(in srgb, {sec} {p}%, {m['sec_dark_to']});")
    for i,p in enumerate([70,50,32,16]):
        L.append(f"  --color-secondary-light-{i+1}: color-mix(in srgb, {sec} {p}%, {m['sec_light_to']});")
    for a in range(10,100,10):
        L.append(f"  --color-secondary-alpha-{a}: color-mix(in srgb, {sec} {a}%, transparent);")
    for k,v in m['flat'].items():
        L.append(f"  --color-{k}: {v};")
    return "\n".join(L)

light = dict(ink='#1d1d1f', paper='#ffffff', primary='#1d1d1f', contrast='#ffffff',
  dark_to='black', light_to='white', secondary='#d2d2d7', sec_dark_to='#1d1d1f', sec_light_to='#ffffff',
  flat={
  'body':'#fbfbfd','box-header':'#f5f5f7','box-body':'#ffffff','box-body-highlight':'#f5f5f7',
  'text-dark':'#000000','text':'#1d1d1f','text-light':'#424245','text-light-1':'#515154',
  'text-light-2':'#6e6e73','text-light-3':'#86868b',
  'footer':'transparent','timeline':'#d2d2d7',
  'input-text':'#1d1d1f','input-background':'#ffffff','input-toggle-background':'#d2d2d7',
  'input-border':'#d2d2d7','input-border-hover':'#a1a1a6',
  'light':'rgba(0,0,0,.03)','light-border':'rgba(0,0,0,.08)',
  'hover':'rgba(0,0,0,.04)','hover-opaque':'#f5f5f7','active':'rgba(0,0,0,.07)',
  'menu':'rgba(255,255,255,.78)','card':'#ffffff',
  'markup-table-row':'rgba(0,0,0,.025)','markup-code-block':'rgba(0,0,0,.04)','markup-code-inline':'rgba(0,0,0,.06)',
  'button':'#ffffff','code-bg':'#fbfbfd','shadow':'rgba(0,0,0,.10)','shadow-opaque':'#d2d2d7',
  'secondary-bg':'#f5f5f7','expand-button':'#e8e8ed','placeholder-text':'#86868b',
  'editor-line-highlight':'rgba(0,0,0,.04)','caret':'#1d1d1f',
  'reaction-bg':'rgba(0,0,0,.04)','reaction-hover-bg':'rgba(0,0,0,.08)','reaction-active-bg':'rgba(0,0,0,.12)',
  'tooltip-text':'#ffffff','tooltip-bg':'rgba(29,29,31,.92)',
  'nav-bg':'rgba(251,251,253,.72)','nav-hover-bg':'rgba(0,0,0,.05)','nav-text':'#1d1d1f',
  'secondary-nav-bg':'#fbfbfd','label-text':'#1d1d1f','label-bg':'rgba(0,0,0,.06)',
  'label-hover-bg':'rgba(0,0,0,.10)','label-active-bg':'rgba(0,0,0,.16)',
  'accent':'#1d1d1f','small-accent':'rgba(0,0,0,.06)','overlay-backdrop':'rgba(0,0,0,.28)',
  'blue':'#1d1d1f','link':'#1d1d1f',
  })
dark = dict(ink='#f5f5f7', paper='#000000', primary='#f5f5f7', contrast='#000000',
  dark_to='white', light_to='black', secondary='#38383a', sec_dark_to='#f5f5f7', sec_light_to='#000000',
  flat={
  'body':'#000000','box-header':'#1c1c1e','box-body':'#0d0d0e','box-body-highlight':'#1c1c1e',
  'text-dark':'#ffffff','text':'#f5f5f7','text-light':'#d1d1d6','text-light-1':'#c7c7cc',
  'text-light-2':'#a1a1a6','text-light-3':'#8e8e93',
  'footer':'transparent','timeline':'#38383a',
  'input-text':'#f5f5f7','input-background':'#1c1c1e','input-toggle-background':'#3a3a3c',
  'input-border':'#38383a','input-border-hover':'#636366',
  'light':'rgba(255,255,255,.04)','light-border':'rgba(255,255,255,.10)',
  'hover':'rgba(255,255,255,.06)','hover-opaque':'#1c1c1e','active':'rgba(255,255,255,.10)',
  'menu':'rgba(28,28,30,.78)','card':'#0d0d0e',
  'markup-table-row':'rgba(255,255,255,.03)','markup-code-block':'rgba(255,255,255,.05)','markup-code-inline':'rgba(255,255,255,.08)',
  'button':'#1c1c1e','code-bg':'#0d0d0e','shadow':'rgba(0,0,0,.5)','shadow-opaque':'#000000',
  'secondary-bg':'#1c1c1e','expand-button':'#2c2c2e','placeholder-text':'#8e8e93',
  'editor-line-highlight':'rgba(255,255,255,.05)','caret':'#f5f5f7',
  'reaction-bg':'rgba(255,255,255,.06)','reaction-hover-bg':'rgba(255,255,255,.10)','reaction-active-bg':'rgba(255,255,255,.14)',
  'tooltip-text':'#000000','tooltip-bg':'rgba(245,245,247,.92)',
  'nav-bg':'rgba(0,0,0,.66)','nav-hover-bg':'rgba(255,255,255,.08)','nav-text':'#f5f5f7',
  'secondary-nav-bg':'#000000','label-text':'#f5f5f7','label-bg':'rgba(255,255,255,.10)',
  'label-hover-bg':'rgba(255,255,255,.14)','label-active-bg':'rgba(255,255,255,.20)',
  'accent':'#f5f5f7','small-accent':'rgba(255,255,255,.08)','overlay-backdrop':'rgba(0,0,0,.5)',
  'blue':'#f5f5f7','link':'#f5f5f7',
  })
print("@media (prefers-color-scheme: light) {\n:root {\n  color-scheme: light;\n" + palette(light) + "\n}\n}\n")
print("@media (prefers-color-scheme: dark) {\n:root {\n  color-scheme: dark;\n" + palette(dark) + "\n}\n}\n")
