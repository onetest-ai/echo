// The Browser panel's tools inside the page (`browser.rs`): each call is `(function(op, a){…})(op, args)` and returns
// a JSON-able answer. Refs (`e12`) name the elements the last snapshot listed; they live in a symbol on `document`.
(function (op, a) {
  const K = Symbol.for('echo.browser')
  const st = document[K] || (document[K] = { refs: new Map(), next: 1, ids: new WeakMap() })
  const visible = (el) => {
    const r = el.getBoundingClientRect(), s = getComputedStyle(el)
    return r.width > 0 && r.height > 0 && s.visibility !== 'hidden' && s.display !== 'none'
  }
  const refOf = (el) => {
    let id = st.ids.get(el)
    if (!id) { id = `e${st.next++}`; st.ids.set(el, id) }
    st.refs.set(id, new WeakRef(el))
    return id
  }
  const byRef = (r) => {
    const w = st.refs.get(String(r || '')), el = w && w.deref()
    if (!el || !el.isConnected) throw new Error(`no element ${r} on the page now: take a snapshot again`)
    return el
  }
  const clip = (s, n) => { s = String(s || '').replace(/\s+/g, ' ').trim(); return s.length > n ? s.slice(0, n - 1) + '…' : s }
  const ROLE = { A: 'link', BUTTON: 'button', SELECT: 'combobox', TEXTAREA: 'textbox', H1: 'heading', H2: 'heading', H3: 'heading', H4: 'heading', H5: 'heading', H6: 'heading', IMG: 'img', LI: 'listitem', TABLE: 'table', TR: 'row', TH: 'columnheader', TD: 'cell', LABEL: 'label', SUMMARY: 'button', P: 'paragraph' }
  const roleOf = (el) => {
    const r = el.getAttribute('role')
    if (r) return r
    if (el.tagName === 'INPUT') return { checkbox: 'checkbox', radio: 'radio', button: 'button', submit: 'button', range: 'slider' }[el.type] || 'textbox'
    return ROLE[el.tagName] || ''
  }
  const acts = (el) => /^(A|BUTTON|INPUT|SELECT|TEXTAREA|SUMMARY)$/.test(el.tagName) || el.hasAttribute('onclick') || el.tabIndex >= 0 && el.tagName !== 'BODY' || ['button', 'link', 'tab', 'menuitem', 'checkbox', 'option', 'switch'].includes(el.getAttribute('role'))
  const ownText = (el) => [...el.childNodes].filter((n) => n.nodeType === 3).map((n) => n.textContent).join(' ')
  function snapshot() {
    st.refs = new Map()
    const out = []
    const walk = (el, depth) => {
      if (!(el instanceof Element) || /^(SCRIPT|STYLE|NOSCRIPT|TEMPLATE|HEAD)$/.test(el.tagName)) return
      if (!visible(el) && el.tagName !== 'BODY') return
      const role = roleOf(el), act = acts(el)
      const name = clip(el.getAttribute('aria-label') || (el.tagName === 'IMG' ? el.alt : '') || (act || /^H\d$/.test(el.tagName) ? el.innerText : ownText(el)), 120)
      let shown = false
      if (act || role || name) {
        if (act || name) {
          let line = `${'  '.repeat(depth)}- ${role || 'text'}${name ? ` "${name}"` : ''}`
          if (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT') {
            if (el.type === 'password') line += ' [password]'
            else if (el.type === 'checkbox' || el.type === 'radio') line += el.checked ? ' [checked]' : ''
            else line += ` value="${clip(el.value, 80)}"`
            if (el.placeholder) line += ` placeholder="${clip(el.placeholder, 60)}"`
          }
          if (act) line += ` [${refOf(el)}]`
          out.push(line)
          shown = true
        }
      }
      if (act && el.tagName !== 'SELECT') return
      for (const c of el.children) walk(c, depth + (shown ? 1 : 0))
    }
    walk(document.body || document.documentElement, 0)
    return { url: location.href, title: document.title, page: out.join('\n').slice(0, 60000) }
  }
  const local = () => !/^https?:$/.test(location.protocol)
  switch (op) {
    case 'snapshot': return snapshot()
    case 'click': {
      const el = byRef(a.ref)
      if (!local()) {
        const f = el.closest && el.closest('form')
        if (f && (el.type === 'submit' || (el.tagName === 'BUTTON' && el.type !== 'button'))) throw new Error('sending a form on a web page is the user\'s to do: ask them to press it in the Browser panel')
      }
      el.scrollIntoView({ block: 'center' })
      const r = el.getBoundingClientRect(), o = { bubbles: true, cancelable: true, view: window, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }
      for (const t of ['pointerdown', 'mousedown', 'pointerup', 'mouseup']) el.dispatchEvent(new (t.startsWith('pointer') ? PointerEvent : MouseEvent)(t, o))
      el.click()
      return { done: true }
    }
    case 'type': {
      const el = byRef(a.ref)
      if (el.type === 'password') throw new Error('typing into a password field is the user\'s to do')
      el.focus()
      const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype
      const set = Object.getOwnPropertyDescriptor(proto, 'value')
      set && set.set ? set.set.call(el, String(a.text)) : (el.value = String(a.text))
      el.dispatchEvent(new Event('input', { bubbles: true }))
      el.dispatchEvent(new Event('change', { bubbles: true }))
      if (a.submit) {
        if (!local() && el.form) throw new Error('sending a form on a web page is the user\'s to do: the text is typed, ask them to send it')
        for (const t of ['keydown', 'keypress', 'keyup']) el.dispatchEvent(new KeyboardEvent(t, { key: 'Enter', code: 'Enter', keyCode: 13, bubbles: true }))
        if (el.form) el.form.requestSubmit()
      }
      return { done: true }
    }
    case 'select': {
      const el = byRef(a.ref)
      const opt = [...el.options].find((o) => o.value === a.value || o.text.trim() === a.value)
      if (!opt) throw new Error(`no option “${a.value}”`)
      el.value = opt.value
      el.dispatchEvent(new Event('input', { bubbles: true }))
      el.dispatchEvent(new Event('change', { bubbles: true }))
      return { done: true }
    }
    case 'key': {
      const el = a.ref ? byRef(a.ref) : document.activeElement || document.body
      const o = { key: a.key, code: a.key.length === 1 ? `Key${a.key.toUpperCase()}` : a.key, bubbles: true, cancelable: true }
      el.dispatchEvent(new KeyboardEvent('keydown', o))
      el.dispatchEvent(new KeyboardEvent('keyup', o))
      return { done: true }
    }
    case 'find': return { found: (document.body && document.body.innerText || '').includes(a.text) }
    case 'console': {
      const log = window[Symbol.for('echo.console')] || []
      return { messages: log.filter((m) => m.n > (a.since || 0)).slice(-200) }
    }
    case 'where': return { url: location.href, title: document.title, scroll: [scrollX, scrollY] }
    case 'scroll': scrollTo(a.x || 0, a.y || 0); return { done: true }
    default: throw new Error(`no tool ${op}`)
  }
})
