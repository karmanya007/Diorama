<script>
  // The layers, front to back, and adding new ones.
  import { attempt } from '../state.svelte.js';
  import * as api from '../api.js';
  import { msg, tr } from '../i18n.svelte.js';

  let { editor } = $props();

  const ICONS = {
    image: 'M4 5h16v14H4zm2 12h12l-4-6-3 4-2-2z',
    video: 'M4 6h11v12H4zm12 4 4-3v10l-4-3z',
    text: 'M5 5h14v4h-2V7h-4v10h2v2H9v-2h2V7H7v2H5z',
    color: 'M12 3s6 7 6 11a6 6 0 0 1-12 0c0-4 6-11 6-11z',
    adjustment: 'M4 7h9v2H4zm11-2h2v6h-2zm2 2h3v2h-3zM4 15h3v2H4zm3-2h2v6H7zm2 2h11v2H9z',
    particles: 'M6 6h3v3H6zm9-1h2v2h-2zM11 11h3v3h-3zM5 15h2v2H5zm11 1h3v3h-3zm-5 3h2v2h-2z',
  };

  // Front first, as in other editors; the document counts from the back.
  const list = $derived([...editor.layers].reverse());
  let renaming = $state(null);
  // Dragging a layer: which, and the gap (counted from the front) it would
  // go to. By pointer: the window takes files dropped on it, and some
  // webviews then have no dragging of elements.
  let dragging = $state(null);
  let gap = $state(null);
  let pressed = null;
  let rows;

  const name = (l) => l.name || tr({ image: msg('Image'), video: msg('Video'), text: msg('Text'), color: msg('Colour'), adjustment: msg('Adjustment'), particles: msg('Particles') }[l.type] ?? msg('Layer'));

  const files = (kind) =>
    attempt(async () => {
      const paths = await api.pickFiles(kind);
      for (const path of paths) await editor.addFile(path);
    });

  const add = {
    text: () => editor.add({ name: tr('Text'), type: 'text', text: tr('Text'), color: '#ffffff', 'font-size': Math.round(editor.size[1] / 12), position: [0, 0] }),
    color: () => editor.add({ name: tr('Colour'), type: 'color', color: '#4060a0', size: editor.size.map((v) => Math.round(v / 3)), position: [0, 0] }),
    adjustment: () => editor.add({ name: tr('Adjustment'), type: 'adjustment', effects: [{ type: 'vignette' }] }),
    particles: () => editor.add({ name: tr('Snow'), type: 'particles', preset: 'snow' }),
  };

  function press(e, id) {
    if (e.button !== 0 || e.target.closest('button, input')) return;
    pressed = { id, y: e.clientY, row: e.currentTarget, pointer: e.pointerId };
  }

  function drag(e) {
    if (!pressed) return;
    if (!dragging) {
      if (Math.abs(e.clientY - pressed.y) < 5) return;
      pressed.row.setPointerCapture(pressed.pointer);
      dragging = pressed.id;
      editor.selected = pressed.id;
    }
    const boxes = [...rows.querySelectorAll('.layer')].map((r) => r.getBoundingClientRect());
    gap = boxes.filter((b) => e.clientY > b.top + b.height / 2).length;
    // Near the ends of a long list it scrolls.
    const view = rows.getBoundingClientRect();
    if (e.clientY < view.top + 24) rows.scrollBy(0, -10);
    if (e.clientY > view.bottom - 24) rows.scrollBy(0, 10);
  }

  function release() {
    if (dragging && gap !== null) {
      const from = list.findIndex((l) => l.id === dragging);
      const to = gap > from ? gap - 1 : gap;
      // The document counts from the back.
      if (to !== from) editor.reorder(dragging, list.length - 1 - to);
    }
    cancel();
  }

  function cancel() {
    pressed = dragging = gap = null;
  }

  function rename(layer, text) {
    renaming = null;
    editor.edit(layer.id, (l) => (l.name = text.trim() || undefined));
  }
</script>

<aside>
  <div class="add">
    <button onclick={() => files('image')} title={tr('Add pictures')}>{tr('Image')}</button>
    <button onclick={() => files('video')} title={tr('Add a video')}>{tr('Video')}</button>
    <button onclick={add.text}>{tr('Text')}</button>
    <button onclick={add.color}>{tr('Colour')}</button>
    <button onclick={add.adjustment} title={tr('Effects over everything below')}>{tr('Adjustment')}</button>
    <button onclick={add.particles} title={tr('Snow, rain, fireflies…')}>{tr('Particles')}</button>
  </div>

  <div class="list scroll" role="listbox" aria-label={tr('Layers')} bind:this={rows}>
    {#each list as layer, i (layer.id)}
      <div
        class="layer"
        role="option"
        tabindex="0"
        aria-selected={editor.selected === layer.id}
        class:on={editor.selected === layer.id}
        class:hidden={editor.value(layer.visible, true) === false}
        class:dragging={dragging === layer.id}
        class:before={dragging && gap === i}
        class:after={dragging && gap === i + 1 && i === list.length - 1}
        onpointerdown={(e) => press(e, layer.id)}
        onpointermove={drag}
        onpointerup={release}
        onpointercancel={cancel}
        onlostpointercapture={cancel}
        onclick={() => (editor.selected = layer.id)}
        ondblclick={() => (renaming = layer.id)}
        onkeydown={(e) => {
          if (e.target !== e.currentTarget) return;
          const at = editor.layers.findIndex((l) => l.id === layer.id);
          if (e.key === 'Enter') editor.selected = layer.id;
          else if (e.key === 'F2') renaming = layer.id;
          else if (e.altKey && e.key === 'ArrowUp') editor.reorder(layer.id, at + 1);
          else if (e.altKey && e.key === 'ArrowDown') editor.reorder(layer.id, at - 1);
          else return;
          e.preventDefault();
          e.stopPropagation();
        }}
      >
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d={ICONS[layer.type] ?? ICONS.image} /></svg>
        {#if renaming === layer.id}
          <!-- svelte-ignore a11y_autofocus -->
          <input
            class="grow"
            type="text"
            value={name(layer)}
            maxlength="80"
            autofocus
            aria-label={tr('Layer name')}
            onblur={(e) => rename(layer, e.currentTarget.value)}
            onkeydown={(e) => { if (e.key === 'Enter') e.currentTarget.blur(); if (e.key === 'Escape') renaming = null; e.stopPropagation(); }}
          />
        {:else}
          <span class="grow name" title={name(layer)}>{name(layer)}</span>
          {#if layer.effects?.length}<span class="chip" title={tr('Effects')}>{layer.effects.length}</span>{/if}
          <button
            class="ghost small"
            title={editor.value(layer.visible, true) === false ? tr('Show|a layer') : tr('Hide')}
            aria-label={editor.value(layer.visible, true) === false ? tr('Show|a layer') : tr('Hide')}
            onclick={(e) => { e.stopPropagation(); const hidden = editor.value(layer.visible, true) === false; editor.edit(layer.id, (l) => editor.assign(l, 'visible', editor.bound(l.visible) ? hidden : hidden ? undefined : false)); }}
          >
            {editor.value(layer.visible, true) === false ? '○' : '●'}
          </button>
        {/if}
      </div>
    {:else}
      <p class="muted pad">{tr('Add a picture to start, or drop files here.')}</p>
    {/each}
  </div>

  <div class="tools">
    <button disabled={!editor.layer} onclick={() => editor.reorder(editor.selected, editor.layers.length)} title={tr('Bring to the front')}>{tr('Front|of the layers')}</button>
    <button disabled={!editor.layer} onclick={() => editor.reorder(editor.selected, 0)} title={tr('Send to the back')}>{tr('Back|of the layers')}</button>
    <button disabled={!editor.layer} onclick={() => editor.duplicate(editor.selected)} title={tr('Duplicate (Ctrl+D)')}>{tr('Copy|a layer')}</button>
    <button class="danger" disabled={!editor.layer} onclick={() => editor.remove(editor.selected)} title={tr('Delete (Del)')}>{tr('Delete')}</button>
  </div>
</aside>

<style>
  aside {
    width: 236px;
    display: flex;
    flex-direction: column;
    min-height: 0;
    background: var(--panel);
    border-right: 1px solid var(--line);
  }

  .add,
  .tools {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    padding: 10px;
  }

  .add button,
  .tools button {
    flex: 1 1 auto;
    padding: 5px 8px;
    font-size: 13px;
  }

  .add {
    border-bottom: 1px solid var(--line);
  }

  .tools {
    border-top: 1px solid var(--line);
  }

  .list {
    flex: 1;
    min-height: 0;
    padding: 6px;
  }

  .layer {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 8px;
    border-radius: 8px;
    border-top: 2px solid transparent;
    border-bottom: 2px solid transparent;
    cursor: default;
    touch-action: none;
  }

  .layer:hover {
    background: var(--panel-2);
  }

  .layer.on {
    background: var(--accent-soft);
  }

  .layer.before {
    border-top-color: var(--accent);
  }

  .layer.after {
    border-bottom-color: var(--accent);
  }

  .layer.dragging {
    opacity: 0.6;
  }

  .layer.hidden .name,
  .layer.hidden svg {
    opacity: 0.45;
  }

  .layer:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }

  svg {
    width: 16px;
    height: 16px;
    flex: none;
    fill: var(--muted);
  }

  .grow {
    flex: 1;
    min-width: 0;
  }

  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .small {
    padding: 0 6px;
  }

  .pad {
    padding: 10px;
  }
</style>
