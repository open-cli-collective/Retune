/** Keeps the keys of an input method, as for Japanese or Korean, from every handler of the window: there Enter
 * confirms a word and Escape drops it. WebKit sends that Enter when the composition is already over. Only the key
 * code 229 still tells it apart. */
export function ignoreInputMethodKeys() {
  window.addEventListener('keydown', (event) => {
    if (event.isComposing || event.keyCode === 229) event.stopImmediatePropagation()
  }, true)
}
