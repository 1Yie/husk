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
      inset: -42px;
      background: radial-gradient(
        circle,
        #8b7cf77a,
        #5884ff38 44%,
        transparent 70%
      );
      animation: breathe 2s ease-in-out infinite alternate;
    }
    #pointer.hovering::before {
      inset: -48px;
      background: radial-gradient(
        circle,
        #8b7cf7a8,
        #5884ff4a 46%,
        transparent 72%
      );
      opacity: 1;
    }
    #pointer.hovering:not(.pressed) #wave {
      opacity: 0.72;
      transform: scale(1.65);
      transition: opacity 180ms ease-out, transform 220ms cubic-bezier(.2, 1.3, .4, 1);
    }
    #pointer.hovering:not(.pressed) svg {
      transform: scale(1.06);
      transition: transform 180ms ease-out;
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
    #arrow {
      top: -4px;
      left: -4px;
    }
    #wave {
      inset: -9px;
      border: 1.5px solid #9687ff;
      opacity: 0;
    }
    @keyframes breathe {
      0%,
      100% {
        opacity: 0.62;
      }
      50% {
        opacity: 1;
      }
    }
    @keyframes press {
      0%,
      100% {
        transform: scale(1);
      }
      36% {
        transform: scale(0.8);
      }
      76% {
        transform: scale(1.055);
      }
    }
    @keyframes ripple {
      from {
        opacity: 0.95;
        transform: scale(0.55);
      }
      to {
        opacity: 0;
        transform: scale(3.4);
      }
    }
    .pressed svg {
      animation: press 220ms ease-out;
    }
    .pressed #wave {
      animation: ripple 450ms ease-out;
    }
    @media (prefers-reduced-motion: reduce) {
      #pointer::before,
      .pressed svg,
      .pressed #wave {
        animation: none;
      }
      #pointer.hovering:not(.pressed) #wave,
      #pointer.hovering:not(.pressed) svg {
        transition: none;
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
    if (now - started >= 425 || reduced.matches) return settle();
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
    const t = Math.max(0, (now - started - 250) / 175);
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
      pointer.classList.remove("pressed", "scrolling", "hovering");
      vx = vy = 0;
    },
    move(a, b, smooth, onDone) {
      target = [a, b];
      done = onDone;
      cancelAnimationFrame(frame);
      pointer.classList.remove("pressed", "scrolling", "hovering");
      if (!smooth || pointer.hidden || document.hidden || reduced.matches) {
        pointer.hidden = false;
        settle();
        return false;
      }
      // Continue from the rendered tip if a drag interrupts a move.
      ({ x, y } = pointer.getBoundingClientRect());
      last = started = performance.now();
      frame = requestAnimationFrame(tick);
      return true;
    },
    hover() {
      if (pointer.hidden) return;
      settle();
      pointer.classList.remove("pressed", "scrolling");
      pointer.classList.add("hovering");
    },
    dragMove(a, b) {
      target = [a, b];
      cancelAnimationFrame(frame);
      pointer.hidden = false;
      pointer.classList.remove("scrolling", "hovering");
      pointer.classList.add("pressed");
      draw(1);
    },
    press(on) {
      if (pointer.hidden) return;
      pointer.classList.remove("scrolling", "hovering");
      pointer.classList.toggle("pressed", Boolean(on));
    },
    scroll(angle) {
      if (pointer.hidden) return;
      settle();
      pointer.classList.remove("pressed", "scrolling", "hovering");
      pointer.style.setProperty("--direction", angle + "deg");
      void pointer.offsetWidth;
      pointer.classList.add("scrolling");
    },
    click() {
      if (pointer.hidden) return;
      settle();
      pointer.classList.remove("pressed", "scrolling", "hovering");
      if (reduced.matches) return;
      void pointer.offsetWidth;
      pointer.classList.add("pressed");
    },
    hide() {
      done = undefined;
      pointer.style.visibility = "hidden";
      pointer.classList.remove("pressed", "scrolling", "hovering");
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
