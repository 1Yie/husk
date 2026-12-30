// Shared by the desktop overlay and the private shadow tree in each browser tab.
function createHuskCursor(host) {
  const root = host.attachShadow({ mode: "closed" });
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(`
    :host {
      all: initial !important;
      position: fixed !important;
      inset: 0 !important;
      display: block !important;
      pointer-events: none !important;
      overflow: hidden !important;
      z-index: 2147483647 !important;
    }
    #pointer {
      position: absolute;
      left: 0;
      top: 0;
      width: 0;
      height: 0;
      will-change: transform;
    }
    #pointer::before,
    #wave {
      content: '';
      position: absolute;
      border-radius: 50%;
    }
    #pointer::before {
      inset: -26px;
      background: radial-gradient(
        circle,
        #8b7cf752 0%,
        #5884ff24 46%,
        transparent 72%
      );
      opacity: 0.72;
      transition: transform 200ms cubic-bezier(.22, 1, .36, 1), opacity 200ms ease-out;
      animation: breathe 2.4s ease-in-out infinite;
    }
    #pointer.hovering::before {
      animation: none;
      transform: scale(1.16);
      opacity: 0.96;
    }
    #pointer.pressed:not(.dragging)::before,
    #pointer.released::before {
      animation: halo-pulse 380ms cubic-bezier(.16, 1, .3, 1);
    }
    #pointer.dragging::before {
      animation: none;
      transform: scale(0.82);
      opacity: 0.94;
    }
    #pointer.hovering:not(.pressed):not(.released) #wave {
      opacity: 0.62;
      transform: scale(0.72);
      transition: opacity 160ms ease-out, transform 200ms cubic-bezier(.22, 1, .36, 1);
    }
    #pointer.hovering:not(.pressed):not(.released) svg {
      transform: scale(1.05);
    }
    #pointer.scrolling::after {
      content: "";
      position: absolute;
      left: 22px;
      top: 4px;
      width: 8px;
      height: 8px;
      border: solid #7967ef;
      border-width: 0 3px 3px 0;
      border-radius: 1px;
      filter: drop-shadow(0 0 1.5px white);
      animation: wheel 620ms ease-out both;
    }
    @keyframes wheel {
      from { transform: rotate(var(--direction)) translateY(-4px) rotate(45deg); }
      55% { opacity: 1; }
      to { opacity: 0; transform: rotate(var(--direction)) translateY(9px) rotate(45deg); }
    }
    @keyframes wheel-static {
      to { opacity: 0; }
    }
    @media (prefers-reduced-motion: reduce) {
      #pointer.scrolling::after {
        transform: rotate(calc(var(--direction) + 45deg));
        animation: wheel-static 620ms step-end both;
      }
    }
    #arrow,
    svg {
      position: absolute;
      width: 28px;
      height: 28px;
      transform-origin: 4px 4px;
    }
    svg {
      transition: transform 160ms cubic-bezier(.22, 1, .36, 1);
    }
    #arrow {
      top: -4px;
      left: -4px;
    }
    #wave {
      inset: -22px;
      border: 2.5px solid #8b7cf7;
      box-shadow: 0 0 8px #8b7cf745;
      opacity: 0;
      transform: scale(0.24);
    }
    #wave::after {
      content: '';
      position: absolute;
      inset: 0;
      border-radius: 50%;
      background: radial-gradient(
        circle,
        #ffffffb0 0%,
        #8b7cf766 36%,
        #5884ff22 62%,
        transparent 76%
      );
      opacity: 0;
      transform: scale(0.22);
    }
    @keyframes breathe {
      0%,
      100% {
        opacity: 0.68;
        transform: scale(0.92);
      }
      50% {
        opacity: 1;
        transform: scale(1.06);
      }
    }
    @keyframes halo-pulse {
      0% {
        opacity: 0.92;
        transform: scale(1);
      }
      35% {
        opacity: 1;
        transform: scale(1.28);
      }
      100% {
        opacity: 0.72;
        transform: scale(1);
      }
    }
    @keyframes press {
      0%,
      100% {
        transform: scale(1);
      }
      32% {
        transform: scale(0.82);
      }
      72% {
        transform: scale(1.05);
      }
    }
    @keyframes grab {
      0% {
        transform: scale(1);
      }
      45% {
        transform: scale(0.82);
      }
      100% {
        transform: scale(0.9);
      }
    }
    @keyframes release {
      0% {
        transform: scale(0.9);
      }
      48% {
        transform: scale(1.045);
      }
      100% {
        transform: scale(1);
      }
    }
    @keyframes hold-ring {
      0%,
      100% {
        opacity: 0.7;
        transform: scale(0.32);
      }
      50% {
        opacity: 0.94;
        transform: scale(0.37);
      }
    }
    @keyframes ripple {
      0% {
        opacity: 0.96;
        transform: scale(0.24);
      }
      24% {
        opacity: 0.88;
        transform: scale(0.58);
      }
      100% {
        opacity: 0;
        transform: scale(1);
      }
    }
    @keyframes flash {
      0% {
        opacity: 0.92;
        transform: scale(0.22);
      }
      40% {
        opacity: 0.55;
        transform: scale(0.56);
      }
      100% {
        opacity: 0;
        transform: scale(0.74);
      }
    }
    .pressed:not(.dragging) svg {
      animation: press 240ms cubic-bezier(.22, 1, .36, 1);
    }
    .released svg {
      animation: release 260ms cubic-bezier(.22, 1, .36, 1);
    }
    .pressed:not(.dragging) #wave,
    .released #wave {
      animation: ripple 460ms cubic-bezier(.16, 1, .3, 1);
    }
    .pressed:not(.dragging) #wave::after,
    .released #wave::after {
      animation: flash 300ms ease-out;
    }
    #pointer.dragging #wave {
      border-width: 5px;
      box-shadow: 0 0 6px #8b7cf755;
      animation: hold-ring 900ms ease-in-out infinite;
    }
    #pointer.dragging #wave::after {
      opacity: 0.72;
      transform: scale(0.65);
    }
    #pointer.dragging svg {
      animation: grab 200ms cubic-bezier(.22, 1, .36, 1) forwards;
    }
    @media (prefers-reduced-motion: reduce) {
      #pointer::before,
      #pointer.pressed:not(.dragging)::before,
      #pointer.released::before,
      .pressed:not(.dragging) svg,
      .released svg,
      .pressed:not(.dragging) #wave,
      .released #wave,
      .pressed:not(.dragging) #wave::after,
      .released #wave::after,
      #pointer.dragging #wave,
      #pointer.dragging svg {
        animation: none;
      }
      #pointer::before,
      svg,
      #pointer.hovering:not(.pressed):not(.released) #wave {
        transition: none;
      }
      #pointer.dragging #wave {
        border-width: 5px;
        opacity: 0.78;
        transform: scale(0.34);
      }
      #pointer.dragging svg {
        transform: scale(0.9);
      }
    }
  `);
  root.adoptedStyleSheets = [sheet];
  const add = (parent, id) => {
    const node = document.createElement("div");
    node.id = id;
    parent.append(node);
    return node;
  };
  const pointer = add(root, "pointer");
  pointer.hidden = true;
  add(pointer, "wave");
  const arrow = add(pointer, "arrow");
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 28 28");
  const path = document.createElementNS(ns, "path");
  path.setAttribute("d", "M4 4L23 11.5L14.5 14.5L11.5 23Z");
  path.setAttribute("fill", "#8b7cf7");
  path.setAttribute("stroke", "white");
  path.setAttribute("stroke-width", "2.5");
  path.setAttribute("stroke-linejoin", "round");
  svg.append(path);
  arrow.append(svg);
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");

  let target,
    x,
    y,
    vx = 0,
    vy = 0,
    frame,
    last,
    started,
    duration = 425,
    done;

  function draw(finish = 0) {
    const left = x + (target[0] * innerWidth - x) * finish;
    const top = y + (target[1] * innerHeight - y) * finish;
    const tilt = Math.max(-18, Math.min(18, vx * 0.006)) * (1 - finish);
    pointer.style.transform = `translate3d(${left}px,${top}px,0)`;
    arrow.style.transform = `rotate(${tilt}deg)`;
  }
  function settle() {
    if (!target) return;
    cancelAnimationFrame(frame);
    x = target[0] * innerWidth;
    y = target[1] * innerHeight;
    vx = vy = 0;
    draw();
    const cb = done;
    done = undefined;
    cb?.();
  }
  function tick(now) {
    // Bound the integration step even when WebKit skips frames.
    if (now - started >= duration || reduced.matches) return settle();
    let delta = Math.max(0, now - last) / 1000;
    last = now;
    while (delta > 0) {
      const dt = Math.min(delta, 1 / 120);
      vx += (170 * (target[0] * innerWidth - x) - 24 * vx) * dt;
      vy += (170 * (target[1] * innerHeight - y) - 24 * vy) * dt;
      x += vx * dt;
      y += vy * dt;
      delta -= dt;
    }
    // Ease out the residual spring distance before the real click.
    const t = Math.max(0, ((now - started) * 425 / duration - 250) / 175);
    draw(t * t * (3 - 2 * t));
    frame = requestAnimationFrame(tick);
  }
  const cursor = {
    pointer,
    reduced,
    clear() {
      cancelAnimationFrame(frame);
      target = undefined;
      done = undefined;
      pointer.hidden = true;
      pointer.classList.remove("pressed", "dragging", "released", "scrolling", "hovering");
      vx = vy = 0;
    },
    move(a, b, smooth, onDone) {
      target = [a, b];
      done = onDone;
      cancelAnimationFrame(frame);
      pointer.classList.remove("pressed", "dragging", "released", "scrolling", "hovering");
      if (!smooth || pointer.hidden || document.hidden || reduced.matches) {
        pointer.hidden = false;
        settle();
        return false;
      }
      // Continue from the rendered tip if a drag interrupts a move.
      ({ x, y } = pointer.getBoundingClientRect());
      // Only acknowledged desktop moves block the next input.
      const distance = Math.hypot(a * innerWidth - x, b * innerHeight - y);
      if (onDone && distance <= 2) {
        settle();
        return false;
      }
      duration = onDone ? Math.min(425, 70 + distance * 0.9) : 425;
      last = started = performance.now();
      frame = requestAnimationFrame(tick);
      return true;
    },
    hover() {
      if (pointer.hidden) return;
      settle();
      pointer.classList.remove("pressed", "dragging", "released", "scrolling");
      pointer.classList.add("hovering");
    },
    dragMove(a, b) {
      target = [a, b];
      cancelAnimationFrame(frame);
      pointer.hidden = false;
      pointer.classList.remove("released", "scrolling", "hovering");
      pointer.classList.add("pressed", "dragging");
      draw(1);
    },
    press(on) {
      if (pointer.hidden) return;
      pointer.classList.remove("scrolling", "hovering");
      if (on) {
        pointer.classList.remove("released");
        pointer.classList.add("pressed", "dragging");
      } else {
        const wasDragging = pointer.classList.contains("dragging");
        pointer.classList.remove("pressed", "dragging", "released");
        if (wasDragging && !reduced.matches) {
          void pointer.offsetWidth;
          pointer.classList.add("released");
        }
      }
    },
    scroll(angle) {
      if (pointer.hidden) return;
      settle();
      pointer.classList.remove("pressed", "dragging", "released", "scrolling", "hovering");
      pointer.style.setProperty("--direction", angle + "deg");
      void pointer.offsetWidth;
      pointer.classList.add("scrolling");
    },
    click() {
      if (pointer.hidden) return;
      settle();
      pointer.classList.remove("pressed", "dragging", "released", "scrolling", "hovering");
      if (reduced.matches) return;
      void pointer.offsetWidth;
      pointer.classList.add("pressed");
    },
    hide() {
      done = undefined;
      pointer.style.visibility = "hidden";
      pointer.classList.remove("pressed", "dragging", "released", "scrolling", "hovering");
    },
    restore() {
      pointer.style.visibility = "";
    },
  };
  // WebKit suspends animation frames for occluded windows. Don't
  // replay the previous movement when the target is uncovered.
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) settle();
  });
  addEventListener("resize", settle);
  reduced.addEventListener("change", settle);
  return cursor;
}
