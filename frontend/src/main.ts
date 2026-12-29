import { mount } from 'svelte'
import './app.css'
import App from './App.svelte'
import { applyTheme, loadTheme } from './lib/theme'

declare global {
  interface Window {
    /** WebView2 (wry) only; absent in a plain browser. */
    ipc?: { postMessage(message: string): void }
  }
}

// Before the first paint; App keeps it in sync afterwards.
applyTheme(loadTheme())()

const app = mount(App, { target: document.getElementById('app')! })

// The native window stays hidden until this (backend/recorder/src/window.rs), so it
// appears with the app drawn. Not requestAnimationFrame: it does not run while hidden.
setTimeout(() => window.ipc?.postMessage('ready'), 0)

export default app
