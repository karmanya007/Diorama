<script>
  import { app, attempt, refreshStatus, toast, monitorName, costOf, weight, itemFor } from './state.svelte.js';
  import * as api from './api.js';
  import Preview from './Preview.svelte';
  import Properties from './Properties.svelte';
  import { tr, trn } from './i18n.svelte.js';

  const item = $derived(app.selected);
  const cost = $derived(item ? costOf(item) : null);
  const measured = $derived(cost ? Math.max(1, Math.round(cost.seconds / 60)) : 0);
  const megapixels = $derived(cost ? (cost.pixels / 1e6).toFixed(1) : '');
  const sentence = (word) => word.charAt(0).toUpperCase() + word.slice(1);
  const mine = (path) => item && itemFor(path)?.path === item.path;
  // How the item plays where it shows, and its conversion (P4).
  const playing = $derived(outputs.map((o) => o.content).find((c) => c && mine(c.path)) ?? null);
  const conversion = $derived((app.status?.conversions ?? []).find((c) => mine(c.path)) ?? null);

  // Web pages that need a library from the internet (network off by default).
  const hosts = $derived([...new Set((playing?.blocked ?? []).map((u) => u.split('/')[2] ?? u))].join(', '));
  async function setNetwork(allow) {
    const where = outputs.filter((o) => o.content && mine(o.content.path)).map((o) => o.id);
    await attempt(async () => {
      await api.setNetwork(item.path, allow, where, playing);
      toast(allow ? tr('Internet access allowed') : tr('Internet access off'));
      await refreshStatus();
    });
  }

  async function convert() {
    await attempt(async () => {
      await api.convert(item.path);
      await refreshStatus();
    });
  }
  const outputs = $derived(app.status?.outputs ?? []);
  let fit = $state('');
  let layout = $state('per-output');
  let busy = $state(false);
  let lists = $state([]);
  let addTo = $state('');

  $effect(() => {
    // Playlists for "Add to playlist", fetched when another item opens.
    item;
    attempt(async () => (lists = await api.playlists()));
  });

  const size = (b) =>
    b > 1e9 ? `${(b / 1e9).toFixed(1)} GB` : b > 1e6 ? `${(b / 1e6).toFixed(1)} MB` : `${Math.ceil(b / 1e3)} KB`;
  // Workshop descriptions use BBCode.
  const plain = (s) => s.replace(/\[\/?[a-z*]+(?:=[^\]]*)?\]/gi, '').trim();

  function toggle(id) {
    app.target = app.target.includes(id) ? app.target.filter((x) => x !== id) : [...app.target, id];
  }

  async function show() {
    busy = true;
    await attempt(async () => {
      const span = layout === 'span' && (app.target.length === 0 || app.target.length > 1);
      await api.setWallpaper(item.path, app.target, fit || undefined, span ? 'span' : 'per-output');
      toast(tr('Showing {title}', { title: item.title }));
      await refreshStatus();
    });
    busy = false;
  }

  async function addToPlaylist() {
    const name = addTo === '+' ? prompt(tr('New playlist name'))?.trim() : addTo;
    addTo = '';
    if (!name) return;
    await attempt(async () => {
      const existing = lists.find((p) => p.name === name);
      const playlist = existing
        ? { ...existing, items: [...existing.items, item.path] }
        : { name, items: [item.path], order: 'sequential', schedule: { mode: 'interval', minutes: 30 } };
      if (playlist.schedule.mode === 'time-of-day') {
        // A new time-of-day entry starts an hour after the last one.
        const last = playlist.schedule.starts.at(-1) ?? 420;
        playlist.schedule = { ...playlist.schedule, starts: [...playlist.schedule.starts, (last + 60) % 1440] };
      }
      await api.savePlaylist(playlist);
      lists = await api.playlists();
      toast(tr('Added to {name}', { name }));
    });
  }
</script>

<aside class="scroll">
  <div class="hero">
    <Preview path={item.preview} live alt={item.title} />
    <button class="close ghost" onclick={() => (app.selected = null)} aria-label={tr('Close')}>✕</button>
  </div>
  <div class="body">
    <h2>{item.title}</h2>
    <div class="row wrap">
      <span class="chip">{tr(item.kind)}</span>
      {#if item.rating !== 'unknown'}<span class="chip">{tr(item.rating)}</span>{/if}
      <span class="chip">{size(item.size)}</span>
      <span class="chip">{item.source === 'workshop' ? `Workshop ${item.workshop_id ?? ''}` : item.source === 'folder' ? tr('My folder') : 'Wallpaper Engine'}</span>
    </div>
    {#if item.tags.length}
      <div class="row wrap">
        {#each item.tags as t (t)}<span class="chip tag">{t}</span>{/each}
      </div>
    {/if}
    {#if item.description}
      <p class="desc">{plain(item.description)}</p>
    {/if}
    {#if conversion && !conversion.error}
      <div class="notice">
        <span>{tr('Converting for hardware decoding… {percent}%', { percent: Math.round(conversion.progress * 100) })}</span>
        <progress max="1" value={conversion.progress}></progress>
      </div>
    {:else if conversion?.error}
      <div class="notice">
        <span>{tr('Converting failed: {error}', { error: conversion.error })}</span>
        <button onclick={convert}>{tr('Try again')}</button>
      </div>
    {:else if playing?.converted}
      <p class="muted small">{tr('Plays a copy converted for hardware decoding.')}</p>
    {:else if playing?.software_decode}
      <div class="notice">
        <span>{tr('Your graphics card cannot decode this video, so the processor does (costly). Convert it to a copy the graphics card decodes, sized for your monitors?')}</span>
        <button onclick={convert}>{tr('Convert')}</button>
      </div>
    {/if}
    {#if playing?.kind === 'web'}
      {#if !playing.network && playing.blocked?.length}
        <div class="notice">
          <span>
            {playing.stuck
              ? tr('This wallpaper needs files from the internet ({hosts}) and has frozen without them. Diorama keeps wallpapers offline unless you allow it.', { hosts })
              : tr('This wallpaper needs files from the internet ({hosts}) and can stay blank or freeze without them. Diorama keeps wallpapers offline unless you allow it.', { hosts })}
          </span>
          <button onclick={() => setNetwork(true)}>{tr('Allow internet access')}</button>
        </div>
      {/if}
      <label class="row small">
        <input type="checkbox" checked={playing.network} onchange={(e) => setNetwork(e.currentTarget.checked)} />
        {tr('Allow internet access (weather, fonts, libraries the page loads)')}
      </label>
    {/if}
    {#if cost}
      <p class="cost">
        <span class="dot {weight(cost)}"></span>
        <span>
          <strong>{sentence(tr(weight(cost)))}</strong>:
          {tr('{gpu}% GPU, {cpu}% CPU, {vram} MB video memory, {ram} MB memory', { gpu: cost.gpu.toFixed(1), cpu: cost.cpu.toFixed(1), vram: cost.vram_mb, ram: cost.ram_mb })}
          <span class="muted">
            {cost.fps
              ? trn(measured, '(measured {n} min on {pixels} megapixels at {fps} fps)', '(measured {n} min on {pixels} megapixels at {fps} fps)', { pixels: megapixels, fps: cost.fps })
              : trn(measured, '(measured {n} min on {pixels} megapixels)', '(measured {n} min on {pixels} megapixels)', { pixels: megapixels })}
          </span>
        </span>
      </p>
    {/if}

    {#if item.editable}
      <div class="row">
        <button onclick={() => (app.editing = item.path)}>{tr('Edit')}</button>
        <span class="muted small">{tr('Made with Diorama: yours to change.')}</span>
      </div>
    {/if}

    <h3>{tr('Show on')}</h3>
    <div class="row wrap">
      <button class="pill" class:on={app.target.length === 0} onclick={() => (app.target = [])}>{tr('All monitors')}</button>
      {#each outputs as o (o.id)}
        <button class="pill" class:on={app.target.includes(o.id)} onclick={() => toggle(o.id)}>
          {monitorName(o)}{o.primary ? ' ★' : ''}
        </button>
      {/each}
    </div>
    {#if outputs.length > 1 && app.target.length !== 1}
      <div class="segmented" role="group" aria-label={tr('Layout')}>
        <button class:on={layout === 'per-output'} onclick={() => (layout = 'per-output')}>{tr('Whole picture on each')}</button>
        <button class:on={layout === 'span'} onclick={() => (layout = 'span')}>{tr('Span across them')}</button>
      </div>
    {/if}
    <div class="row">
      <select bind:value={fit} aria-label={tr('Fit')}>
        <option value="">{tr('Fit: as before')}</option>
        <option value="fill">{tr('Fill (crop)')}</option>
        <option value="fit">{tr('Fit (bars)')}</option>
        <option value="stretch">{tr('Stretch')}</option>
      </select>
      <div class="spacer"></div>
      <button class="primary" onclick={show} disabled={busy || !app.status}>
        {busy ? tr('Loading…') : tr('Show|on the desktop')}
      </button>
    </div>
    <div class="row">
      <select bind:value={addTo} onchange={addToPlaylist} aria-label={tr('Add to playlist')}>
        <option value="">{tr('Add to playlist…')}</option>
        {#each lists as p (p.name)}<option value={p.name}>{p.name}</option>{/each}
        <option value="+">{tr('New playlist…')}</option>
      </select>
    </div>

    {#if (item.properties && Object.keys(item.properties).length) || item.kind === 'scene'}
      <h3>{tr('Properties')}</h3>
      <Properties {item} />
    {/if}
  </div>
</aside>

<style>
  aside {
    width: 380px;
    border-left: 1px solid var(--line);
    background: var(--panel);
    display: flex;
    flex-direction: column;
  }

  .hero {
    position: relative;
    aspect-ratio: 16 / 10;
    flex: none;
    background: var(--panel-2);
  }

  .close {
    position: absolute;
    top: 8px;
    right: 8px;
    background: rgba(10, 8, 20, 0.55);
    color: #fff;
    border-radius: 50%;
    width: 30px;
    height: 30px;
    padding: 0;
  }

  .body {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 16px 18px 24px;
  }

  .body h3 {
    margin-top: 6px;
  }

  .wrap {
    flex-wrap: wrap;
  }

  .tag {
    background: var(--accent-soft);
    color: var(--text);
  }

  .desc {
    margin: 0;
    color: var(--muted);
    white-space: pre-line;
    max-height: 8.5em;
    overflow: auto;
    user-select: text;
  }

  .pill {
    border-radius: 999px;
    padding: 4px 12px;
  }

  .segmented {
    display: flex;
    border: 1px solid var(--line);
    border-radius: 9px;
    overflow: hidden;
  }

  .segmented button {
    flex: 1;
    border: none;
    border-radius: 0;
    background: transparent;
    padding: 6px 8px;
  }

  .segmented button.on {
    background: var(--accent-soft);
    font-weight: 600;
  }

  .pill.on {
    background: var(--accent-soft);
    border-color: var(--accent);
    font-weight: 600;
  }

  select {
    min-width: 0;
  }

  .cost {
    display: flex;
    gap: 8px;
    align-items: baseline;
    margin: 0;
    font-size: 13px;
  }

  .dot {
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--ok);
  }

  .dot.moderate {
    background: var(--warn);
  }

  .dot.heavy {
    background: var(--danger);
  }

  .notice {
    display: flex;
    flex-direction: column;
    gap: 8px;
    align-items: flex-start;
    padding: 10px 12px;
    border-radius: var(--radius);
    border: 1px solid var(--warn);
    font-size: 13px;
  }

  .notice progress {
    width: 100%;
    accent-color: var(--accent);
  }

  .small {
    margin: 0;
    font-size: 12px;
  }
</style>
