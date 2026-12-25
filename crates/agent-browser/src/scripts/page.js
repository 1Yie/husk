// Installed before page scripts. No IPC, credentials or event contents leave the page.
// Only the host requests a step, and checks the task again between steps.
(() => {
  if (window !== window.top) return;
  let lastInput = -Infinity;
  let composing = false;
  let dragging = false;
  let interrupted = false;
  let task;
  let next = 0;
  const generation = crypto.getRandomValues(new Uint32Array(1))[0] + 1;
  const refs = new Map();
  let revision = 0,
    cursor,
    transfer,
    activeDrag;
  let surface, pointer, feedback;
  function clearPointer() {
    feedback = undefined;
    cancelDrag();
    pointer?.clear();
    surface?.remove();
  }
  window.addEventListener("pagehide", clearPointer);
  function preview(el, args, ref) {
    try {
      if (!pointer) {
        surface = document.createElement("div");
        surface.setAttribute("aria-hidden", "true");
        pointer = createHuskCursor(surface);
      }
      if (!surface.isConnected) document.documentElement.append(surface);
      const rect = el.getBoundingClientRect();
      const left = Math.max(0, rect.left);
      const right = Math.min(innerWidth, rect.right);
      const top = Math.max(0, rect.top);
      const bottom = Math.min(innerHeight, rect.bottom);
      if (left >= right || top >= bottom) {
        clearPointer();
        return { highlighted: false };
      }
      const moving = pointer.move(
        (left + right) / (2 * innerWidth),
        (top + bottom) / (2 * innerHeight),
        args.smooth !== false,
      );
      feedback = args.clickFeedback !== false ? ref : undefined;
      return { highlighted: true, moving };
    } catch {
      // A page that prevents drawing must not break the underlying action.
      return { highlighted: false };
    }
  }
  const changed = () => {
    revision++;
    cursor = undefined;
  };
  // Mounting or clearing the pointer must not invalidate a pagination token.
  new MutationObserver((records) => {
    if (records.some((r) => !surface || r.type !== "childList" ||
      r.addedNodes.length + r.removedNodes.length !== 1 ||
      (r.addedNodes[0] ?? r.removedNodes[0]) !== surface)) changed();
  }).observe(document, {
    subtree: true,
    attributes: true,
    childList: true,
    characterData: true,
  });
  const bytes = (s) => new TextEncoder().encode(s).length;
  const sensitiveEditor = () =>
    Array.from(document.querySelectorAll("textarea,[contenteditable]")).some(
      privateField,
    );
  const viewport = () =>
    [
      generation,
      revision,
      scrollX,
      scrollY,
      innerWidth,
      innerHeight,
      devicePixelRatio,
    ].join("-");
  function pageStart(args) {
    const name = JSON.stringify([
      args.action,
      args.mode,
      args.kind,
      args.target,
    ]);
    if (
      args.cursor &&
      (cursor?.token !== args.cursor ||
        cursor.name !== name ||
        cursor.view !== viewport())
    )
      return;

    cursor = undefined;
    return (data, more) => {
      const token = more ? generation + "-" + ++next : null;
      if (more) cursor = { name, token, offset: more, view: viewport() };
      return {
        result: JSON.stringify({
          document: generation,
          revision,
          ...data,
          truncated: !!more,
          nextCursor: token,
        }),
      };
    };
  }
  // Download once. Later calls only inspect this transfer. Never follow redirects
  // or hand an arbitrary path to the OS download manager.
  async function download(url, job) {
    try {
      const res = await fetch(url, {
        mode: "same-origin",
        redirect: "error",
        signal: AbortSignal.timeout(15000),
      });
      const limit = 4194304;
      if (!res.ok || Number(res.headers.get("content-length")) > limit)
        throw Error();
      const reader = res.body.getReader();
      let raw = "";
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        if (raw.length + value.length > limit) {
          void reader.cancel();
          throw Error();
        }
        for (let i = 0; i < value.length; i += 8192)
          raw += String.fromCharCode(...value.subarray(i, i + 8192));
      }
      job.reply = { download: btoa(raw) };
    } catch {
      job.reply = { error: "Download failed. Use a same-origin link to a file up to 4 MiB." };
    }
  }
  const fields = "input,textarea,select,[contenteditable=true]";
  const searchButton = ".search-btn,.search-button,.nav-search-btn,[class$='-search-button']";
  const controls =
    searchButton + ",[role=searchbox]," +
    "a[href],button,[role=button],[role=link],[role=checkbox],[role=combobox],[role=option],[role=tab],summary," +
    fields;
  const ordinary = new Set([
    "file",
    "text",
    "search",
    "email",
    "url",
    "tel",
    "number",
    "checkbox",
    "radio",
    "button",
    "submit",
    "reset",
    "image",
  ]);
  const privateField = (el) =>
    el &&
    (el.matches("iframe,object,embed") ||
      (el.localName === "input" && !ordinary.has(el.type)) ||
      /password|passcode|cc-|one-time|otp|secret|token|api.?key|credit.?card|cvv|cvc|密码|验证码|银行卡|安全码|密钥|身份证/i.test(
        [
          el.autocomplete,
          el.name,
          el.id,
          el.placeholder,
          el.getAttribute("aria-label"),
          el.labels?.[0]?.innerText,
        ].join(" "),
      ));
  const human = (e) => {
    if (!e.isTrusted) return;
    if (e.type === "compositionstart") composing = true;
    if (e.type === "compositionend") composing = false;
    if (e.type === "pointerdown") dragging = true;
    if (["pointerup", "pointercancel", "dragend"].includes(e.type))
      dragging = false;
    clearPointer();
    lastInput = performance.now();
    changed();
    interrupted = true;
    refs.clear();
  };
  for (const event of [
    "pointerdown",
    "pointerup",
    "pointercancel",
    "dragend",
    "wheel",
    "keydown",
    "input",
    "paste",
    "compositionstart",
    "compositionend",
  ])
    window.addEventListener(event, human, { capture: true, passive: true });
  window.addEventListener("blur", (e) => {
    if (!e.isTrusted) return;
    // Losing the window can swallow pointerup or compositionend, but is not input.
    composing = false;
    dragging = false;
  });
  const label = (el) =>
    (
      el.getAttribute("aria-label") ||
      el.getAttribute("aria-labelledby")?.split(/\s+/)
        .map((id) => document.getElementById(id)?.innerText || "").join(" ").trim() ||
      el.placeholder ||
      el.title ||
      el.labels?.[0]?.innerText ||
      (el.matches("input[type=submit],input[type=button]") ? el.value : "") ||
      (el.matches(fields) ? "" : el.innerText?.trim()) ||
      el.querySelector("svg[aria-label]")?.getAttribute("aria-label") ||
      el.querySelector("svg title")?.textContent ||
      el.querySelector("img[alt]")?.alt ||
      (el.matches(searchButton) ? "搜索" : "") ||
      ""
    )
      .trim()
      .slice(0, 160);
  const isSearch = (el) =>
    el.matches('input[type="search"],[role="searchbox"]') ||
    (el.matches("input:not([type]),input[type=text],textarea") &&
      (el.name === "q" ||
        /search|搜索|检索/i.test([el.name, el.id, el.className, el.enterKeyHint, label(el)].join(" ")) ||
        !!el.closest('[role="search"],search,form[action*="search"],.nav-search,[class*="search-box"],[class*="search-form"]')));
  const role = (el) =>
    (el.matches("input[type=file]") ? "file" : el.getAttribute("role")) ||
    (isSearch(el) && "searchbox") ||
    (el.matches("input[type=submit],input[type=button]," + searchButton) && "button") ||
    (el.matches("a")
      ? "link"
      : el.matches("input,textarea")
        ? ["checkbox", "radio", "button"].includes(el.type)
          ? el.type
          : "textbox"
        : el.matches("select")
          ? "combobox"
          : el.localName);
  const usable = (el) =>
    !!el?.isConnected &&
    !!el.getClientRects().length &&
    !privateField(el) &&
    !el.matches(":disabled,[aria-disabled=true]") &&
    !el.closest("[inert],[aria-hidden=true]") &&
    getComputedStyle(el).visibility === "visible";
  const matches = (el, target) => {
    const name = label(el).toLowerCase();
    if (target.role)
      return (
        (role(el) === target.role ||
          (target.role === "searchbox" && isSearch(el))) &&
        (!target.name || name.includes(target.name.toLowerCase()))
      );
    const query = (target.text || target.label || "").toLowerCase();
    return name.includes(query) || (["搜索", "检索", "search"].includes(query) && isSearch(el));
  };
  function cancelDrag() {
    if (!activeDrag) return;
    const { source, dataTransfer } = activeDrag;
    activeDrag = undefined;
    pointer?.press(false);
    source.dispatchEvent(new PointerEvent("pointercancel", { bubbles: true, pointerId: 1, pointerType: "mouse" }));
    if (dataTransfer) source.dispatchEvent(new DragEvent("dragend", { bubbles: true, dataTransfer }));
  }
  function validEntry(entry, target) {
    return !!entry && usable(entry.el) && entry.name === label(entry.el) &&
      entry.href === entry.el.href && entry.role === role(entry.el) &&
      (target?.name == null || target.name === entry.name) &&
      (target?.role == null || target.role === role(entry.el));
  }
  function scrollPage(el, args) {
    const pos = () => el === window ? [scrollX, scrollY] : [el.scrollLeft, el.scrollTop];
    const [x, y] = pos();
    el.scrollBy({left: args.deltaX ?? 0, top: args.deltaY ?? 0, behavior: "instant"});
    const [endX, endY] = pos();
    const deltaX = Math.round(endX - x), deltaY = Math.round(endY - y);
    return { result: deltaX || deltaY ? "Scrolled" : "No movement", deltaX, deltaY };
  }
  function run(origin, id, args) {
    if (location.origin !== origin) return { error: "Page origin changed" };
    if (args.action === "cursor_clear") {
      if (task === id) clearPointer();
      return {};
    }
    if (args.action === "drag_cancel") {
      if (task === id) cancelDrag();
      return { result: "Drag canceled" };
    }
    const firstStep = task !== id;
    if (firstStep) {
      clearPointer();
      task = id;
      changed();
      transfer = undefined;
      refs.clear();
      interrupted = false;
    }
    if (!document.body || !document.activeElement) return { wait: "load" };
    let focused = document.activeElement;
    while (focused.shadowRoot?.activeElement)
      focused = focused.shadowRoot.activeElement;
    if (privateField(focused) || focused.matches("input[type=file]"))
      return { wait: "private" };
    if (composing || dragging || performance.now() - lastInput < 1500)
      return { wait: "user" };
    const action = args.action;
    const target = args.target || {};
    const ref = typeof target === "string" ? target : target.ref;
    const entry = refs.get(ref);
    if (
      entry &&
      ((target.role != null && target.role !== role(entry.el)) ||
        (target.name != null && target.name !== label(entry.el)))
    )
      return { interrupted: true };
    if (
      firstStep &&
      ![
        "read",
        "find",
        "navigate",
        "wait_for",
        "wait_for_load",
        "extract",
        "capture_check",
      ].includes(action)
    )
      return { interrupted: true };
    if (
      interrupted &&
      !args.waitForPage &&
      action !== "read" &&
      action !== "find" &&
      action !== "capture_check"
    )
      return { interrupted: true };
    if (action === "capture_check") {
      clearPointer();
      if (
        sensitiveEditor() ||
        [...document.querySelectorAll("input")].some(
          (e) => privateField(e) && e.value,
        )
      )
        return { error: "Cannot capture sensitive input" };
      if (ref) {
        if (!entry || !usable(entry.el) || label(entry.el) !== entry.name)
          return { error: "Stale screenshot reference. Take a fresh snapshot." };
        const { left, top, right, bottom } = entry.el.getBoundingClientRect();
        const rect = [
          Math.max(0, left / innerWidth),
          Math.max(0, top / innerHeight),
          Math.min(1, right / innerWidth),
          Math.min(1, bottom / innerHeight),
        ];
        if (rect[0] >= rect[2] || rect[1] >= rect[3])
          return { error: "Scroll the target into view first." };
        return { stamp: viewport(), rect };
      }
      return { stamp: viewport() };
    }
    if (action === "read" || action === "find" || action === "extract") {
      const [start, offset] = args.cursor && cursor ? cursor.offset : [0, 0];
      const finish = pageStart(args);
      if (!finish) return { error: "Page or cursor changed. Take a fresh snapshot." };
      if (
        ref &&
        (!entry || !usable(entry.el) || label(entry.el) !== entry.name)
      )
        return { interrupted: true };
      if (action === "extract") {
        if (sensitiveEditor()) return { error: "Cannot extract sensitive editor content" };
        const root = entry?.el ?? document.body;
        const kind = args.kind;
        const selector = kind === "table" ? "tr" : "li";
        const source =
          kind === "text"
            ? root.innerText.split("\n")
            : root.matches(selector)
              ? [root]
              : root.querySelectorAll(selector);
        const items = [];
        let size = 0,
          i = start;
        for (; i < source.length; i++) {
          const node = source[i];
          if (kind !== "text" && !usable(node)) continue;
          const item =
            kind === "text"
              ? node
              : kind === "table"
                ? Array.from(node.cells, (c) => c.innerText)
                : node.innerText;
          const n = bytes(JSON.stringify(item)) + 1;
          if (n > 28000) return { error: "Item too large. Narrow the extraction scope." };
          if (size + n > 28000 || items.length >= 120) break;
          size += n;
          items.push(item);
        }
        return finish(
          {
            kind,
            items,
            source: location.origin + location.pathname.slice(0, 1024),
          },
          i < source.length ? [i, 0] : null,
        );
      }
      const query = (
        target.text ||
        target.label ||
        target.name ||
        ""
      ).toLowerCase();
      const elements = [];
      const candidates = ref
        ? [entry?.el]
        : document.querySelectorAll(controls + ",table,ul,ol");
      refs.clear();
      interrupted = false;
      let i = start,
        size = 0;
      for (; i < candidates.length; i++) {
        const el = candidates[i];
        if (!usable(el) || !matches(el, target)) continue;
        const key = "@r" + generation + ++next;
        const name = label(el);
        const item = {
          ref: key,
          role: role(el),
          name,
        };
        // Include ordinary form state so a task can resume a partially filled
        // search. Do not expose file paths or the values of protected controls.
        if (el.matches("select")) {
          item.value = el.value.slice(0, 160);
          item.options = Array.from(el.options)
            .slice(0, 12)
            .map((o) => ({
              name: o.label.slice(0, 72),
              value: o.value.slice(0, 72),
              disabled: o.disabled,
            }));
          if (el.options.length > 12) item.moreOptions = true;
        } else if (el.matches("input[type=checkbox],input[type=radio]")) {
          item.checked = el.checked;
        } else if (
          el.matches("input:not([type]),input[type=search],input[type=text]") &&
          !el.matches("[autocomplete]:not([autocomplete=off])")
        ) {
          item.value = el.value.slice(0, 256);
        }
        const n = bytes(JSON.stringify(item)) + 1;
        if (elements.length >= 120 || size + n > 20000) break;
        size += n;
        refs.set(key, { el, name, role: item.role, href: el.href, form: el.form, action: el.form?.action, formAction: el.formAction });
        elements.push(item);
      }
      const body =
        args.mode === "interactive" || sensitiveEditor()
          ? ""
          : document.body.innerText
              .split("\n")
              .filter((line) => !query || line.toLowerCase().includes(query))
              .join("\n");
      let text = body.slice(offset, offset + 12000);
      while (bytes(JSON.stringify(text)) + size > 28000)
        text = text.slice(0, Math.floor(text.length * 0.85));
      if (/[\uD800-\uDBFF]$/.test(text)) text = text.slice(0, -1);
      const end = offset + text.length;
      return finish(
        {
          title: document.title.slice(0, 250),
          scroll: { x: scrollX, y: scrollY },
          elements,
          text,
        },
        i < candidates.length || end < body.length ? [i, end] : null,
      );
    }
    if (action === "navigate") return { result: "ready" };
    if (action === "wait_for_load")
      return document.readyState === "complete"
        ? { result: "Loaded" }
        : { wait: "load" };
    if (action === "drag_move") {
      if (!activeDrag) return { interrupted: true };
      const x = Number(args.x), y = Number(args.y);
      if (!Number.isFinite(x) || !Number.isFinite(y)) return { error: "Invalid drag coordinates" };
      if (pointer && !pointer.pointer.hidden) {
        pointer.dragMove(
          Math.max(0, Math.min(1, x / innerWidth)),
          Math.max(0, Math.min(1, y / innerHeight)),
        );
      }
      const over = document.elementFromPoint(x, y) || activeDrag.source;
      if (activeDrag.over !== over) {
        if (activeDrag.dataTransfer) {
          activeDrag.over?.dispatchEvent(
            new DragEvent("dragleave", { bubbles: true, cancelable: true, clientX: x, clientY: y, dataTransfer: activeDrag.dataTransfer }),
          );
          over?.dispatchEvent(
            new DragEvent("dragenter", { bubbles: true, cancelable: true, clientX: x, clientY: y, dataTransfer: activeDrag.dataTransfer }),
          );
        }
        activeDrag.over = over;
      }
      over?.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, cancelable: true, clientX: x, clientY: y, buttons: 1, pointerId: 1, pointerType: "mouse" }));
      over?.dispatchEvent(new MouseEvent("mousemove", { bubbles: true, cancelable: true, clientX: x, clientY: y, buttons: 1 }));
      if (activeDrag.dataTransfer) {
        activeDrag.source.dispatchEvent(new DragEvent("drag", { bubbles: true, cancelable: true, clientX: x, clientY: y, dataTransfer: activeDrag.dataTransfer }));
        over?.dispatchEvent(new DragEvent("dragover", { bubbles: true, cancelable: true, clientX: x, clientY: y, dataTransfer: activeDrag.dataTransfer }));
      }
      return { result: "Drag moved" };
    }
    if (action === "drag_end") {
      if (!activeDrag) return { interrupted: true };
      const { source, dataTransfer, destination, to } = activeDrag;
      const x = Number(args.x), y = Number(args.y);
      const dropTarget = document.elementFromPoint(x, y);
      const stillTargeted = () => source.isConnected && validEntry(destination, to) &&
        destination.el.contains(dropTarget) && document.elementFromPoint(x, y) === dropTarget;
      if (dataTransfer && stillTargeted())
        dropTarget.dispatchEvent(new DragEvent("dragover", { bubbles: true, cancelable: true, clientX: x, clientY: y, dataTransfer }));
      if (!stillTargeted()) {
        cancelDrag();
        return { interrupted: true };
      }
      activeDrag = undefined;
      if (dataTransfer) {
        dropTarget?.dispatchEvent(new DragEvent("drop", { bubbles: true, cancelable: true, clientX: x, clientY: y, dataTransfer }));
        source?.dispatchEvent(new DragEvent("dragend", { bubbles: true, clientX: x, clientY: y, dataTransfer }));
      }
      dropTarget?.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, cancelable: true, clientX: x, clientY: y, pointerId: 1, pointerType: "mouse" }));
      dropTarget?.dispatchEvent(new MouseEvent("mouseup", { bubbles: true, cancelable: true, clientX: x, clientY: y }));
      if (pointer) pointer.press(false);
      return { result: "Drag dispatched. Verify the effect." };
    }
    if (action === "scroll" && !ref) {
      return scrollPage(window, args);
    }
    if (ref && !entry) return { interrupted: true };
    const el = ref
      ? entry.el
      : Array.from(document.querySelectorAll(controls)).find(
          (e) => usable(e) && matches(e, target),
        );
    if (action === "wait_for") {
      if (target.text && sensitiveEditor())
        return { error: "Cannot search sensitive editor content" };
      const present = target.text
        ? document.body.innerText
            .toLowerCase()
            .includes(target.text.toLowerCase())
        : usable(el);
      return present === (args.state !== "hidden")
        ? { result: "Matched" }
        : { wait: "element" };
    }
    if (!validEntry(entry, target))
      return { interrupted: true };
    if (action === "highlight") {
      if (args.kind === "download" && transfer?.ref === ref)
        return { highlighted: false };
      el.scrollIntoView({
        block: "nearest",
        inline: "nearest",
        behavior: "instant",
      });
      return preview(el, args, ref);
    }
    if (action === "upload_check") {
      if (!el.matches("input[type=file]"))
        return { error: "Expected a file input" };
      return { stamp: viewport(), name: entry.name };
    }
    if (action === "upload") {
      if (args.stamp !== viewport()) return { interrupted: true };
      if (
        !el.matches("input[type=file]") ||
        typeof args.data !== "string" ||
        !args.filename
      )
        return { error: "Expected a file input and a workspace attachment" };
      const data = new DataTransfer();
      data.items.add(
        new File(
          [Uint8Array.from(atob(args.data), (c) => c.charCodeAt(0))],
          args.filename,
        ),
      );
      el.files = data.files;
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.dispatchEvent(new Event("change", { bubbles: true }));
      return { result: "File attached. Verify before submitting." };
    }
    if (action === "download") {
      if (
        !el.matches("a[href]") ||
        el.origin !== origin ||
        el.username ||
        el.password
      )
        return { error: "Only same-origin downloads are allowed" };
      if (transfer?.ref !== ref) {
        transfer = { ref };
        void download(el.href, transfer);
      }
      return transfer.reply ?? { wait: "download" };
    }
    if (action === "assert_text")
      return el.innerText.includes(args.text)
        ? { result: "Verified" }
        : { wait: "element" };
    if (action === "scroll") {
      return scrollPage(el, args);
    }
    if (action === "hover") {
      if (pointer && !pointer.pointer.hidden) pointer.hover();
      for (const name of ["pointerover", "pointerenter", "pointermove"])
        el.dispatchEvent(
          new PointerEvent(name, {
            bubbles: name !== "pointerenter",
            pointerId: 1,
            pointerType: "mouse",
          }),
        );
      for (const name of ["mouseover", "mouseenter"])
        el.dispatchEvent(
          new MouseEvent(name, { bubbles: name === "mouseover" }),
        );
      return { result: "Hover dispatched. Verify the effect." };
    }
    if (action === "drag_start") {
      const toRef = typeof args.to === "string" ? args.to : args.to?.ref;
      const toEntry = refs.get(toRef);
      if (!validEntry(toEntry, args.to))
        return { interrupted: true };
      const dest = toEntry.el;
      el.scrollIntoView({ block: "nearest", inline: "nearest", behavior: "instant" });
      dest.scrollIntoView({ block: "nearest", inline: "nearest", behavior: "instant" });
      const sr = el.getBoundingClientRect();
      const er = dest.getBoundingClientRect();
      const sx = (Math.max(0, sr.left) + Math.min(innerWidth, sr.right)) / 2;
      const sy = (Math.max(0, sr.top) + Math.min(innerHeight, sr.bottom)) / 2;
      const ex = (Math.max(0, er.left) + Math.min(innerWidth, er.right)) / 2;
      const ey = (Math.max(0, er.top) + Math.min(innerHeight, er.bottom)) / 2;
      if (!validEntry(entry, target) || !validEntry(toEntry, args.to))
        return { interrupted: true };
      if (!el.contains(document.elementFromPoint(sx, sy)) || !dest.contains(document.elementFromPoint(ex, ey)))
        return { error: "Scroll drag endpoints into view first." };
      if (pointer && !pointer.pointer.hidden) pointer.press(true);
      el.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, clientX: sx, clientY: sy, buttons: 1, pointerId: 1, pointerType: "mouse" }));
      el.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true, clientX: sx, clientY: sy, buttons: 1 }));
      let dataTransfer;
      if (el.draggable) {
        try {
          dataTransfer = new DataTransfer();
          el.dispatchEvent(new DragEvent("dragstart", { bubbles: true, cancelable: true, clientX: sx, clientY: sy, dataTransfer }));
        } catch {
          dataTransfer = undefined;
        }
      }
      activeDrag = { source: el, over: el, dataTransfer, destination: toEntry, to: args.to };
      return { from: [sx, sy], to: [ex, ey], result: "Drag started" };
    }
    if (action === "press") {
      const codes = new Map([["Enter", 13], ["Escape", 27], ["Tab", 9], ["ArrowUp", 38], ["ArrowDown", 40]]);
      const key = args.key;
      if (!codes.has(key) || el.matches("input[type=file],a[download],a[href]"))
        return { error: "Unsupported page key or control" };
      const focusedPage = document.hasFocus();
      if (focusedPage) el.focus({ preventScroll: true });
      const current = () =>
        (!focusedPage || document.activeElement === el) &&
        refs.get(ref) === entry && usable(el) && entry.name === label(el) &&
        !el.matches("input[type=file]");
      if (!current()) return { interrupted: true };
      // DOM events only. Never follow Enter with an implicit submit or native input.
      const send = (type) => el.dispatchEvent(new KeyboardEvent(type, {
        bubbles: true, cancelable: true, key, code: key,
        keyCode: codes.get(key), which: codes.get(key),
      }));
      if (send("keydown") && key === "Enter" && current()) send("keypress");
      if (current()) send("keyup");
      return { actionDispatched: true, result: "DOM key dispatched. Verify the page before proceeding." };
    }
    if (action === "submit") {
      const form = el.form;
      if (entry.form !== form || entry.action !== form?.action || entry.formAction !== el.formAction)
        return { interrupted: true };
      const button = el.type === "submit" ? el : undefined;
      if (!(form instanceof HTMLFormElement) || !el.matches("input,textarea,button,select") ||
          el.matches("button:not([type=submit])[type],input[type=button],input[type=reset]") ||
          Array.from(form.elements).some((field) => field.matches("input[type=file]") ||
            (!field.matches("input[type=hidden]") && privateField(field))))
        return { error: "Expected a non-sensitive form. Ask the user to handle protected inputs." };
      const url = button?.hasAttribute("formaction") ? button.formAction : form.action;
      if (typeof url !== "string" || !/^https?:\/\//i.test(url) ||
          button?.formNoValidate || form.noValidate)
        return { error: "Unsupported form submission" };
      HTMLFormElement.prototype.requestSubmit.call(form, button);
      return { actionDispatched: true, result: "Submission requested. Verify validation and outcome. Do not resubmit." };
    }
    if (action === "click") {
      if (el.matches("input[type=file],a[download]"))
        return { error: "Use browser_upload or browser_download instead." };
      if (el.matches("a[href]") && !/^https?:$/.test(el.protocol))
        return { error: "Unsupported link" };
      if (
        document.hasFocus() &&
        document.activeElement !== el &&
        !el.readOnly &&
        (el.localName === "textarea" ||
          (el.localName === "input" &&
            ["text", "search", "email", "url", "tel", "number"].includes(el.type)))
      ) {
        el.focus({ preventScroll: true });
        // Synchronous focus handlers can replace the control before click.
        if (
          refs.get(ref) !== entry ||
          document.activeElement !== el ||
          !usable(el) ||
          entry.name !== label(el) ||
          (target.role != null && target.role !== role(el))
        )
          return { interrupted: true };
      }
      el.click();
      if (feedback === ref) pointer.click();
      else pointer?.press(false);
      return {
        clickDispatched: true,
        result: "Click dispatched. Verify before proceeding.",
      };
    }
    if (action === "select" && el.matches("select:not([multiple])")) {
      if (![...el.options].some((o) => o.value === args.options && !o.disabled))
        return { error: "Option unavailable" };
      Object.getOwnPropertyDescriptor(
        HTMLSelectElement.prototype,
        "value",
      ).set.call(el, args.options);
    } else if (
      action === "fill" &&
      el.matches(
        "textarea,input:not([type]),input[type=text],input[type=search],input[type=email],input[type=url],input[type=tel],input[type=number]",
      ) &&
      !el.readOnly
    ) {
      const proto =
        el.localName === "input"
          ? HTMLInputElement.prototype
          : HTMLTextAreaElement.prototype;
      Object.getOwnPropertyDescriptor(proto, "value").set.call(el, args.value);
    } else return { error: "Ask the user to operate this control." };
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
    if (action === "select" && feedback === ref) pointer.click();
    return { result: "Updated" };
  }
  Object.defineProperty(window, "__huskPageStep", { value: run });
})();
