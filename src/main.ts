import { mount } from 'svelte';
import './app.css';
import { isDemo } from './lib/ipc';

// Both windows load this page; the query decides which one it is.
const role = new URLSearchParams(location.search).get('window') ?? 'scene';

// Screenshot/documentation mode paints an abstract backdrop on the scene window only;
// the dock stays transparent so its glass layers composite exactly as in real use.
void isDemo()
  .then((demo) => {
    if (demo && role !== 'dock') document.documentElement.classList.add('demo-mode');
  })
  .catch(() => {});
const target = document.getElementById('app');
if (!target) throw new Error('missing #app');

if (role === 'dock') {
  const { default: Dock } = await import('./dock/Dock.svelte');
  mount(Dock, { target });
} else {
  const { default: Scene } = await import('./scene/Scene.svelte');
  mount(Scene, { target });
}
