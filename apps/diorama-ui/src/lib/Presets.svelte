<script>
  import { app, attempt, refreshStatus, toast, itemFor, monitorName } from './state.svelte.js';
  import * as api from './api.js';
  import Preview from './Preview.svelte';
  import { tr } from './i18n.svelte.js';
  import Rich from './Rich.svelte';

  const NUMBERS = [1, 2, 3, 4, 5, 6, 7, 8, 9];
  const MODIFIERS = {
    'ctrl-alt': 'Ctrl+Alt',
    'ctrl-shift': 'Ctrl+Shift',
    'alt-shift': 'Alt+Shift',
    'ctrl-alt-shift': 'Ctrl+Alt+Shift',
  };

  let presets = $state([]);
  let name = $state('');

  const hotkeys = $derived(app.status?.hotkeys);
  const outputs = $derived(app.status?.outputs ?? []);
  const free = $derived(NUMBERS.find((n) => !presets.some((p) => p.number === n)));
  const showing = $derived(outputs.some((o) => o.content));
  const keys = (n) => `${MODIFIERS[hotkeys?.modifiers] ?? 'Ctrl+Alt'}+${n}`;
  const label = (p) => p.name || tr('Preset {number}', { number: p.number });

  const load = () => attempt(async () => (presets = await api.monitorPresets()));
  $effect(() => {
    load();
  });

  const title = (w) =>
    w.playlist
      ? tr('playlist: {name}', { name: w.playlist.name })
      : (itemFor(w.path)?.title ?? w.path.split(/[\\/]/).pop());

  function where(w) {
    if (!w.outputs?.length) return '';
    const names = w.outputs.map((id) => {
      const o = outputs.find((x) => x.id === id);
      return o ? monitorName(o) : tr('a monitor not connected');
    });
    return ` ${tr('on {monitors}', { monitors: names.join(', ') })}`;
  }

  const summary = (p) => p.wallpapers.map((w) => title(w) + where(w)).join(' · ');

  async function change(fn) {
    await attempt(async () => {
      await fn();
      await load();
      await refreshStatus();
    });
  }

  const add = () =>
    change(async () => {
      await api.savePreset(free, name.trim());
      name = '';
    });

  function update(p) {
    if (!confirm(tr('Replace {preset} with what the monitors show now?', { preset: label(p) }))) return;
    change(() => api.savePreset(p.number));
  }

  function remove(p) {
    if (!confirm(tr('Delete {name}?', { name: label(p) }))) return;
    change(() => api.deletePreset(p.number));
  }

  const show = (p) =>
    attempt(async () => {
      await api.usePreset(p.number);
      await refreshStatus();
      toast(tr('Showing {title}', { title: label(p) }));
    });
</script>

<div class="card block">
  <h2>{tr('Presets')}</h2>
  <p class="muted">{tr('Save what the monitors show now, and bring it back later with one click or a hotkey.')}</p>

  {#each presets as p (p.number)}
    {@const first = itemFor(p.wallpapers[0]?.path)}
    <div class="row preset">
      <span class="number">{p.number}</span>
      <span class="thumb"><Preview path={first?.preview ?? (first?.kind === 'image' ? first.path : null)} alt="" /></span>
      <div class="grow">
        <input
          type="text"
          value={p.name}
          maxlength="60"
          placeholder={tr('Preset {number}', { number: p.number })}
          aria-label={tr('Name of preset {number}', { number: p.number })}
          onchange={(e) => change(() => api.renamePreset(p.number, e.currentTarget.value))}
        />
        <div class="muted what" title={summary(p)}>{summary(p)}</div>
      </div>
      {#if hotkeys?.enabled && hotkeys.supported}
        {#if hotkeys.taken?.includes(p.number)}
          <span class="chip warn" title={tr('Another program has this hotkey')}>{tr('{keys} is taken', { keys: keys(p.number) })}</span>
        {:else}
          <span class="chip">{keys(p.number)}</span>
        {/if}
      {/if}
      <button class="primary" onclick={() => show(p)}>{tr('Show|on the desktop')}</button>
      <button onclick={() => update(p)} disabled={!showing} title={tr('Replace it with what the monitors show now')}>{tr('Update')}</button>
      <button class="ghost danger" onclick={() => remove(p)}>{tr('Delete')}</button>
    </div>
  {/each}

  {#if free}
    <div class="row">
      <span class="number">{free}</span>
      <input
        class="grow"
        type="text"
        maxlength="60"
        placeholder={tr('Name (optional)')}
        aria-label={tr('Name of the new preset')}
        bind:value={name}
        onkeydown={(e) => e.key === 'Enter' && showing && add()}
      />
      <button onclick={add} disabled={!showing}>{tr('Save what the monitors show')}</button>
    </div>
  {/if}

  {#if hotkeys?.supported}
    <div class="row wrap">
      <label class="row">
        <input
          type="checkbox"
          checked={hotkeys.enabled}
          onchange={(e) => change(() => api.setHotkeys({ enabled: e.currentTarget.checked }))}
        />
        {tr('Hotkeys:')}
      </label>
      <select
        value={hotkeys.modifiers}
        disabled={!hotkeys.enabled}
        aria-label={tr('Keys held with the number')}
        onchange={(e) => change(() => api.setHotkeys({ modifiers: e.currentTarget.value }))}
      >
        {#each Object.entries(MODIFIERS) as [value, text] (value)}<option {value}>{text}</option>{/each}
      </select>
      <span>{tr('+ the preset\'s number, in any program')}</span>
    </div>
    {#if hotkeys.enabled && hotkeys.modifiers === 'ctrl-alt'}
      <p class="muted">{tr('Where AltGr types symbols on the digit keys, it counts as Ctrl+Alt: choose other keys if one stops working.')}</p>
    {/if}
  {:else if hotkeys}
    <p class="muted">
      <Rich text={tr('This desktop does not let programs set global hotkeys. Bind keys to `diorama preset 1` and so on in its keyboard settings.')} />
    </p>
  {/if}
</div>

<style>
  .block {
    padding: 14px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .block p {
    margin: 0;
  }

  .number {
    width: 22px;
    text-align: center;
    font-weight: 600;
    color: var(--muted);
  }

  .thumb {
    width: 64px;
    height: 40px;
    position: relative;
    flex: none;
    border-radius: 6px;
    overflow: hidden;
    background: var(--panel-2);
  }

  .grow {
    flex: 1;
    min-width: 0;
  }

  .grow input {
    width: 100%;
    max-width: 320px;
  }

  .what {
    font-size: 12px;
    margin-top: 2px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .wrap {
    flex-wrap: wrap;
  }

  .chip.warn {
    color: var(--warn);
  }

  code {
    user-select: text;
  }
</style>
