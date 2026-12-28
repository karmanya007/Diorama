<script>
  // Settings of the selected layer, or of the wallpaper.
  import { attempt } from '../state.svelte.js';
  import * as api from '../api.js';
  import Field from './Field.svelte';
  import FontPicker from './FontPicker.svelte';
  import { sourceOf } from './motion.js';
  import Source from './Source.svelte';
  import ShaderEffect from './ShaderEffect.svelte';
  import ViewerSettings from './ViewerSettings.svelte';
  import { msg, tr } from '../i18n.svelte.js';

  let { editor } = $props();

  const words = (list) => list.map(([id, text]) => [id, tr(text)]);
  const BLENDS = [
    ['normal', msg('Normal')],
    ['add', msg('Add|blend mode')],
    ['multiply', msg('Multiply')],
    ['screen', msg('Screen|blend mode')],
    ['overlay', msg('Overlay')],
    ['darken', msg('Darken')],
    ['lighten', msg('Lighten')],
    ['hard-light', msg('Hard light')],
    ['soft-light', msg('Soft light')],
    ['difference', msg('Difference')],
  ];
  const SIZES = [
    ['1920x1080', '1920 × 1080'],
    ['2560x1440', '2560 × 1440'],
    ['3840x2160', '3840 × 2160 (4K)'],
    ['3440x1440', msg('3440 × 1440 (wide)')],
    ['1080x1920', msg('1080 × 1920 (upright)')],
  ];
  const CURSOR = [['none', msg('Ignores it')], ['follow', msg('Follows it')], ['avoid', msg('Keeps away')]];
  const ALIGN = [['left', msg('Left')], ['center', msg('Centre')], ['right', msg('Right')]];
  const VALIGN = [['top', msg('Top')], ['middle', msg('Middle')], ['bottom', msg('Bottom')]];
  const GROUPS = { blur: msg('Blur'), color: msg('Colour'), style: msg('Style'), motion: msg('Motion'), shape: msg('Shape') };

  const layer = $derived(editor.layer);
  const place = $derived(layer ? editor.place(layer) : null);
  const placed = $derived(layer && layer.type !== 'adjustment');
  const sized = $derived(layer && ['image', 'video', 'color'].includes(layer.type));
  const effectsAllowed = $derived(layer && layer.type !== 'particles');
  const groups = $derived(Object.entries(GROUPS).map(([id, label]) => [label, editor.effects.filter((e) => e.group === id)]));

  // Leaves out what is as it would be without it.
  const set = (key, otherwise) => (v) =>
    editor.edit(layer.id, (l) => editor.assign(l, key, JSON.stringify(v) === JSON.stringify(otherwise) && !sourceOf(l[key]) ? undefined : v), key);
  // `raw`: what the document is to hold (or makes it, within the change).
  const made = (raw) => (typeof raw === 'function' ? raw() : raw);
  const SCRIPTED = ['position', 'scale', 'rotation', 'opacity', 'color', 'tint', 'text', 'visible'];
  const link = (key, moves = true) => ({ key, moves, scripted: SCRIPTED.includes(key), raw: layer[key], set: (raw, kind) => editor.edit(layer.id, (l) => (l[key] = made(raw)), kind && `${key} ${kind}`) });
  const done = () => editor.settle();
  const get = (key, otherwise) => editor.value(layer[key], otherwise);

  function both(v) {
    // Proportions stay: the larger side says how much.
    const [sx, sy] = place.scale;
    const k = sx ? v / sx : 1;
    set('scale', 1)(Math.abs(sx) === Math.abs(sy) ? (sx === sy ? v : [v, sy * k]) : [v, sy * k]);
  }

  const size = $derived.by(() => {
    const b = layer && editor.boxes[layer.id];
    return b ? [Math.round(b.width), Math.round(b.height)] : [0, 0];
  });
  const resizeTo = (i, v) => {
    const now = [...size];
    now[i] = Math.max(1, Math.round(v));
    editor.edit(layer.id, (l) => (l.size = now), 'size');
  };

  const pickAsset = (kind, fn) =>
    attempt(async () => {
      const [path] = await api.pickFiles(kind, false);
      if (path) fn(await api.editorAddAsset(editor.dir, path));
    });

  // ---- effects ---
  const effectOf = (name) => editor.effects.find((e) => e.name === name);
  const edits = (i, fn, kind) => editor.edit(layer.id, (l) => fn(l.effects[i]), kind && `${kind} ${i}`);
  const otherwise = (s) => s.default ?? null;
  // All but the speed an effect moves with can move.
  const effectLink = (i, s, e, effect) => ({
    key: s.key,
    moves: ['number', 'color'].includes(s.type) && effect.animated !== s.key,
    scripted: ['number', 'color'].includes(s.type) && effect.animated !== s.key,
    raw: e[s.key],
    set: (raw, kind) => edits(i, (x) => (x[s.key] = made(raw)), kind && `${s.key} ${kind}`),
  });

  async function addEffect(name) {
    if (name === 'shader') {
      const path = await attempt(async () => (await api.pickFiles('shader', false))[0]);
      const file = path && (await attempt(() => api.editorAddAsset(editor.dir, path)));
      if (file) editor.edit(layer.id, (l) => (l.effects = [...(l.effects ?? []), { type: 'shader', file, values: {} }]));
      return;
    }
    const effect = effectOf(name);
    if (!effect) return;
    const made = { type: name };
    // One that cannot do without an image asks for it first.
    for (const s of effect.settings.filter((s) => s.type === 'image')) {
      const path = await attempt(async () => (await api.pickFiles('image', false))[0]);
      if (!path) return;
      made[s.key] = await attempt(() => api.editorAddAsset(editor.dir, path));
      if (!made[s.key]) return;
    }
    editor.edit(layer.id, (l) => (l.effects = [...(l.effects ?? []), made]));
  }

  function moveEffect(i, by) {
    editor.edit(layer.id, (l) => {
      const j = i + by;
      if (j < 0 || j >= l.effects.length) return;
      [l.effects[i], l.effects[j]] = [l.effects[j], l.effects[i]];
    });
  }

  // ---- wallpaper ---
  const wall = (key, v) => editor.change((doc) => editor.assign(doc, key, v), key);
  const wallLink = (key) => ({ key, moves: false, raw: editor.doc[key], set: (raw) => editor.change((doc) => (doc[key] = made(raw))) });
  const parallax = $derived(editor.doc?.parallax ?? null);
  const setParallax = (key, v) =>
    editor.change((doc) => {
      doc.parallax ??= {};
      editor.assign(doc.parallax, key, v);
    }, `parallax ${key}`);
  const sizeId = $derived(editor.size.join('x'));
</script>

<aside class="scroll">
  {#if layer}
    <h2>{layer.name || layer.type}</h2>

    {#if layer.type === 'text'}
      <section>
        <div class="words">
          <textarea rows="2" maxlength="10000" aria-label={tr('Text')} value={get('text', '')} oninput={(e) => set('text', '')(e.currentTarget.value)} onchange={done}></textarea>
          <Source {editor} link={link('text', false)} label={tr('Text')} kind="text" now={get('text', '')} />
        </div>
        {#if editor.bound(layer.text)}<p class="note">{tr('Viewers can change the text.')}</p>{/if}
        <Field label={tr('Size')} value={get('font-size', 64)} {editor} link={link('font-size', false)} min={1} max={1000} step={1} unit="px" onchange={set('font-size', 64)} ondone={done} />
        <Field label={tr('Colour')} kind="color" value={get('color', '#ffffff')} {editor} link={link('color')} onchange={set('color', '#ffffff')} ondone={done} />
        <FontPicker {editor} {layer} />
        <Field label={tr('Align')} kind="choice" choices={words(ALIGN)} value={get('align', 'center')} onchange={set('align', 'center')} />
        <Field label={tr('Vertical')} kind="choice" choices={words(VALIGN)} value={get('vertical-align', 'middle')} onchange={set('vertical-align', 'middle')} />
        <Field label={tr('Max width')} value={get('max-width', 0)} min={0} max={editor.size[0] * 2} step={10} unit="px" onchange={(v) => set('max-width', 0)(v)} ondone={done} />
      </section>
    {:else if layer.type === 'image' || layer.type === 'video'}
      <section>
        <Field label={tr('File')} kind="file" value={layer.source} onpick={() => pickAsset(layer.type, set('source'))} />
        <Field label={tr('Tint')} kind="color" value={get('tint', '#ffffff')} {editor} link={link('tint')} onchange={set('tint', '#ffffff')} ondone={done} />
        {#if layer.type === 'image'}
          <Field label={tr('Smooth')} kind="flag" value={get('smooth', true)} onchange={set('smooth', true)} />
        {/if}
      </section>
    {:else if layer.type === 'particles'}
      <section>
        <Field label={tr('Kind')} kind="choice" choices={editor.particles.map((p) => [p.name, tr(p.label)])} value={get('preset', 'snow')} onchange={(v) => editor.edit(layer.id, (l) => { l.preset = v; const old = editor.particles.find((p) => p.label === l.name || tr(p.label) === l.name); const now = editor.particles.find((p) => p.name === v); if (!l.name || old) l.name = now && tr(now.label); })} />
        <p class="note">{tr(editor.particles.find((p) => p.name === get('preset', 'snow'))?.about ?? '')}</p>
        <Field label={tr('Amount')} value={get('amount', 1)} {editor} link={link('amount', false)} min={0} max={10} step={0.05} onchange={set('amount', 1)} ondone={done} />
        <Field label={tr('Size')} value={get('size', 1)} {editor} link={link('size', false)} min={0.05} max={10} step={0.05} onchange={set('size', 1)} ondone={done} />
        <Field label={tr('Speed')} value={get('speed', 1)} {editor} link={link('speed', false)} min={0} max={10} step={0.05} onchange={set('speed', 1)} ondone={done} />
        <Field label={tr('Colour')} kind="color" value={get('color', '#ffffff')} {editor} link={link('color')} onchange={set('color', '#ffffff')} ondone={done} />
        <Field label={tr('Where')} kind="pair" value={editor.value(layer.area, editor.size)} min={1} max={100000} step={1} unit="px" onchange={(v) => editor.edit(layer.id, (l) => (l.area = v), 'area')} ondone={done} />
        <Field label={tr('With music')} kind="flag" value={get('music', false)} {editor} link={link('music', false)} onchange={set('music', false)} />
        <Field label={tr('Cursor')} kind="choice" choices={words(CURSOR)} value={get('cursor', 'none')} onchange={set('cursor', 'none')} />
        <Field label={tr('Picture')} kind="file" value={layer.image ?? ''} onpick={() => pickAsset('image', set('image'))} />
        {#if layer.image}<button class="link" onclick={() => set('image')(undefined)}>{tr('Use the built-in picture')}</button>{/if}
        <p class="note">{tr('They appear in “Where” (from the position, before turning): turn the layer to change the way they go.')}</p>
      </section>
    {:else if layer.type === 'color'}
      <section>
        <Field label={tr('Colour')} kind="color" value={get('color', '#ffffff')} {editor} link={link('color')} onchange={set('color', '#ffffff')} ondone={done} />
      </section>
    {/if}

    {#if placed}
      <section>
        <h3>{tr('Place')}</h3>
        <Field label={tr('Position')} kind="pair" {editor} link={link('position')} value={place.position} min={-100000} max={100000} step={1} unit="px" onchange={(v) => set('position')(v)} ondone={done} />
        {#if sized}
          <Field label={tr('Width')} slider={false} value={size[0]} min={1} max={16384} step={1} unit="px" onchange={(v) => resizeTo(0, v)} ondone={done} />
          <Field label={tr('Height')} slider={false} value={size[1]} min={1} max={16384} step={1} unit="px" onchange={(v) => resizeTo(1, v)} ondone={done} />
        {/if}
        <Field label={tr('Scale')} value={place.scale[0]} {editor} link={link('scale')} min={0.01} max={5} step={0.01} onchange={both} ondone={done} />
        <Field label={tr('Rotation')} value={place.rotation} {editor} link={link('rotation')} min={-180} max={180} limit={[-36000, 36000]} step={1} unit="°" onchange={set('rotation', 0)} ondone={done} />
        <Field label={tr('Depth')} value={get('depth', 0)} {editor} link={link('depth', false)} min={-2} max={2} step={0.05} onchange={set('depth', 0)} ondone={done} />
        <p class="note">{tr('Depth: how far it follows the cursor.')}</p>
      </section>
    {/if}

    <section>
      <h3>{tr('Look')}</h3>
      <Field label={tr('Visible')} kind="flag" value={get('visible', true) !== false} {editor} link={link('visible', false)} onchange={set('visible', true)} />
      <Field label={tr('Opacity')} value={get('opacity', 1)} {editor} link={link('opacity')} onchange={set('opacity', 1)} ondone={done} />
{#if layer.type !== 'particles'}
              <Field label={tr('Blend')} kind="choice" choices={words(BLENDS)} value={get('blend', 'normal')} {editor} link={link('blend', false)} onchange={set('blend', 'normal')} />
      {/if}
    </section>

    {#if effectsAllowed}
    <section>
      <h3>{tr('Effects')}</h3>
      {#each layer.effects ?? [] as e, i (i)}
        {@const effect = effectOf(e.type)}
        <div class="effect">
          <div class="row">
            <input type="checkbox" title={tr('On')} checked={editor.value(e.visible, true) !== false} onchange={(ev) => edits(i, (x) => (x.visible = ev.currentTarget.checked ? undefined : false))} />
            <strong class="grow" title={effect ? tr(effect.about) : e.file}>{e.type === 'shader' ? tr('Shader: {file}', { file: String(e.file ?? '').split('/').pop() }) : effect ? tr(effect.label) : e.type}</strong>
            <button class="ghost small" onclick={() => moveEffect(i, -1)} disabled={i === 0} aria-label={tr('Earlier')}>↑</button>
            <button class="ghost small" onclick={() => moveEffect(i, 1)} disabled={i === layer.effects.length - 1} aria-label={tr('Later')}>↓</button>
            <button
              class="ghost small danger"
              aria-label={tr('Remove')}
              onclick={() => editor.edit(layer.id, (l) => { l.effects.splice(i, 1); if (!l.effects.length && l.type !== 'adjustment') l.effects = undefined; })}>✕</button
            >
          </div>
          {#if e.type === 'shader'}
            <ShaderEffect {editor} effect={e} edit={(fn, kind) => edits(i, fn, kind)} pick={() => pickAsset('shader', (path) => edits(i, (x) => (x.file = path)))} />
          {/if}
          {#each effect?.settings ?? [] as s (s.key)}
            <Field
              label={tr(s.label)}
              kind={s.type === 'image' ? 'file' : s.type}
              value={editor.value(e[s.key], otherwise(s))}
              {editor}
              link={s.type === 'image' ? null : effectLink(i, s, e, effect)}
              min={s.min}
              max={s.max}
              step={s.step}
              unit={s.unit ?? ''}
              choices={words(s.choices ?? [])}
              onchange={(v) => edits(i, (x) => editor.assign(x, s.key, v), s.key)}
              ondone={done}
              onpick={() => pickAsset('image', (path) => edits(i, (x) => (x[s.key] = path)))}
            />
          {/each}
        </div>
      {/each}
      <select value="" aria-label={tr('Add an effect')} onchange={(e) => { addEffect(e.currentTarget.value); e.currentTarget.value = ''; }}>
        <option value="">{tr('Add an effect…')}</option>
        {#each groups as [label, list] (label)}
          <optgroup label={tr(label)}>
            {#each list as e (e.name)}<option value={e.name} title={tr(e.about)}>{tr(e.label)}</option>{/each}
          </optgroup>
        {/each}
        <option value="shader" title={tr('A WGSL file of your own')}>{tr('Your own shader…')}</option>
      </select>
    </section>
    {/if}
  {:else}
    <h2>{tr('Wallpaper')}</h2>
    <section>
      <Field label={tr('Size')} kind="choice" value={sizeId} choices={SIZES.some(([id]) => id === sizeId) ? words(SIZES) : [[sizeId, editor.size.join(' × ')], ...words(SIZES)]} onchange={(v) => wall('size', v.split('x').map(Number))} />
      <Field label={tr('Background')} kind="color" value={editor.value(editor.doc.background, '#000000')} {editor} link={wallLink('background')} onchange={(v) => wall('background', v)} ondone={done} />
      <p class="note">{tr('The background shows where no layer covers it.')}</p>
    </section>
    <section>
      <h3>{tr('Parallax')}</h3>
      <Field label={tr('Amount')} value={editor.value(parallax?.amount, parallax ? 0.05 : 0)} {editor} link={parallax ? { key: 'amount', moves: false, raw: parallax.amount, set: (raw) => editor.change((doc) => (doc.parallax.amount = made(raw))) } : null} max={0.2} step={0.005} onchange={(v) => setParallax('amount', v)} ondone={done} />
      <Field label={tr('Smoothing')} value={editor.value(parallax?.smoothing, 0.15)} max={2} step={0.05} unit="s" onchange={(v) => setParallax('smoothing', v)} ondone={done} />
      <p class="note">{tr('Layers with a depth follow the cursor.')}</p>
    </section>
    <ViewerSettings {editor} />
    <section>
      <h3>{tr('In the library')}</h3>
      <textarea rows="3" maxlength="5000" aria-label={tr('Description')} placeholder={tr('Description')} value={editor.project.description ?? ''} onchange={(e) => editor.changeProject((p) => (p.description = e.currentTarget.value))}></textarea>
      <input
        type="text"
        placeholder={tr('Tags, separated by commas')}
        aria-label={tr('Tags')}
        value={(editor.project.tags ?? []).join(', ')}
        onchange={(e) => editor.changeProject((p) => (p.tags = e.currentTarget.value.split(',').map((t) => t.trim()).filter(Boolean)))}
      />
    </section>
  {/if}

  {#if editor.problems.length || editor.scriptProblems.length}
    <section class="problems">
      <h3>{tr('Problems')}</h3>
      {#each [...editor.problems, ...editor.scriptProblems] as p (p)}<p>{p}</p>{/each}
    </section>
  {/if}
</aside>

<style>
  aside {
    width: 320px;
    padding: 12px 14px 24px;
    background: var(--panel);
    border-left: 1px solid var(--line);
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  h2 {
    flex: none;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  section {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .words {
    display: flex;
    align-items: flex-start;
    gap: 4px;
  }

  .words textarea {
    flex: 1;
    min-width: 0;
  }

  textarea {
    resize: vertical;
    font: inherit;
  }

  .effect {
    border: 1px solid var(--line);
    border-radius: 8px;
    padding: 8px 10px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .grow {
    flex: 1;
    min-width: 0;
  }

  .small {
    padding: 0 6px;
  }

  .link {
    border: none;
    background: none;
    padding: 0;
    font-size: 12px;
    color: var(--accent);
    align-self: flex-start;
  }

  .note {
    margin: 0;
    font-size: 12px;
    color: var(--muted);
  }

  .problems p {
    margin: 0;
    font-size: 12px;
    color: var(--warn);
    overflow-wrap: anywhere;
  }
</style>
