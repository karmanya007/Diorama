<script>
  // An effect of the wallpaper's own: its WGSL file and the values it gets
  // (`s.<name>` in the shader, numbers or colours).
  import Field from './Field.svelte';
  import { tr } from '../i18n.svelte.js';
  import Rich from '../Rich.svelte';

  let { editor, effect, edit, pick } = $props();

  let name = $state('');
  let kind = $state('number');

  const names = $derived(Object.keys(effect.values ?? {}));
  const isColor = (v) => {
    const start = v && typeof v === 'object' && !Array.isArray(v) ? (v.value ?? v.from ?? v.keys?.[0]?.v) : v;
    return typeof start === 'string' && start.startsWith('#');
  };
  const made = (raw) => (typeof raw === 'function' ? raw() : raw);
  const valid = $derived(/^[a-z][a-z0-9_]{0,31}$/.test(name) && !/^[ug]_/.test(name) && !names.includes(name));

  function add(e) {
    e.preventDefault();
    if (!valid) return;
    const n = name;
    edit((x) => (x.values = { ...(x.values ?? {}), [n]: kind === 'color' ? '#ffffff' : 0.5 }));
    name = '';
  }

  const link = (key) => ({
    key,
    moves: true,
    scripted: true,
    raw: effect.values[key],
    set: (raw, k) => edit((x) => (x.values[key] = made(raw)), k && `${key} ${k}`),
  });
</script>

<Field label={tr('File')} kind="file" value={effect.file} onpick={pick} />
<Field label={tr('Room')} value={editor.value(effect.room, 0)} min={0} max={1000} step={1} unit="px" onchange={(v) => edit((x) => (x.room = v || undefined), 'room')} />
{#each names as key (key)}
  <div class="value">
    <Field
      label={key}
      kind={isColor(effect.values[key]) ? 'color' : 'number'}
      value={editor.value(effect.values[key], isColor(effect.values[key]) ? '#ffffff' : 0)}
      {editor}
      link={link(key)}
      min={0}
      max={1}
      limit={[-1e9, 1e9]}
      step={0.01}
      onchange={(v) => edit((x) => editor.assign(x.values, key, v), key)}
      ondone={() => editor.settle()}
    />
    <button class="ghost small danger" aria-label={tr('Remove {name}', { name: key })} onclick={() => edit((x) => delete x.values[key])}>✕</button>
  </div>
{/each}
<form class="row add" onsubmit={add}>
  <input type="text" bind:value={name} maxlength="32" placeholder={tr('name')} aria-label={tr('Name of a new value')} spellcheck="false" />
  <select bind:value={kind} aria-label={tr('What it is')}>
    <option value="number">{tr('Number')}</option>
    <option value="color">{tr('Colour')}</option>
  </select>
  <button type="submit" disabled={!valid}>{tr('Add')}</button>
</form>
<p class="note"><Rich text={tr('In the shader: `s.{name}`. `fn effect(uv: vec2<f32>) -> vec4<f32>` draws it, `pixel(uv)` is the layer.', { name: names[0] ?? 'name' })} /></p>

<style>
  .value {
    display: flex;
    align-items: flex-start;
    gap: 2px;
  }

  .value > :global(:first-child) {
    flex: 1;
    min-width: 0;
  }

  .small {
    padding: 0 6px;
  }

  .add input {
    flex: 1;
    min-width: 0;
    font-family: ui-monospace, monospace;
  }

  .note {
    margin: 0;
    font-size: 12px;
    color: var(--muted);
  }

  code {
    user-select: text;
  }
</style>
