const BOARD = document.querySelector(".tier_form");

if (BOARD) {
  const POOL = BOARD.querySelector(".tier_pool .tier_items");
  const PLACEHOLDER = document.createElement("div");
  PLACEHOLDER.className = "tier_placeholder";

  let press = null;
  let drag = null;
  let picked = null;
  let suppressClick = false;
  let lastPointer = "mouse";

  BOARD.classList.add("tier_js");

  // Run a change, then slide every card from its old place to the new one
  function slide(change) {
    const old = new Map();
    for (const el of BOARD.querySelectorAll(".tier_card:not(.tier_hidden), .tier_placeholder")) {
      old.set(el, el.getBoundingClientRect());
    }

    change();

    for (const [el, rect] of old) {
      if (!el.isConnected || el.classList.contains("tier_hidden")) continue;

      // Start from where it is seen now, also mid slide
      el.getAnimations().forEach((a) => a.cancel());
      const now = el.getBoundingClientRect();
      const dx = rect.left - now.left;
      const dy = rect.top - now.top;
      if (!dx && !dy) continue;

      el.animate([{ transform: `translate(${dx}px, ${dy}px)` }, { transform: "none" }], {
        duration: 250,
        easing: "ease-in-out",
      });
    }
  }

  // Put a card into a row, the select follows
  function moveCard(card, row, before) {
    slide(() => {
      row.querySelector(".tier_items").insertBefore(card, before || null);
      card.querySelector(".tier_select").value = row.dataset.tier;
    });
  }

  // Pick a card for tap to place
  function pick(card) {
    if (picked) picked.classList.remove("tier_picked");
    picked = card;
    if (picked) picked.classList.add("tier_picked");
    BOARD.classList.toggle("tier_has_pick", Boolean(picked));
  }

  // Swinging logo, a spring pulls it to the angle of the movement
  function swing() {
    const dx = drag.x - drag.lastX;
    drag.lastX = drag.x;

    const target = Math.max(-90, Math.min(90, dx * 3));
    drag.speed = (drag.speed + (target - drag.angle) * 0.004) * 0.985;
    drag.angle += drag.speed;

    drag.ghost.style.transform = `translate(${drag.x - 24}px, ${drag.y - 10}px) rotate(${drag.angle}deg)`;
    drag.frame = requestAnimationFrame(swing);
  }

  // Start drag with mouse or pen, fingers tap instead
  BOARD.addEventListener("pointerdown", (e) => {
    lastPointer = e.pointerType;
    if (e.pointerType === "touch" || e.button !== 0) return;

    const card = e.target.closest(".tier_card");
    if (!card || e.target.closest("select")) return;

    e.preventDefault();
    press = { card, x: e.clientX, y: e.clientY };
  });

  window.addEventListener("pointermove", (e) => {
    if (!press) return;

    // Drag after a few pixels, a click stays a click
    if (!drag) {
      if (Math.hypot(e.clientX - press.x, e.clientY - press.y) < 5) return;

      const card = press.card;
      const rect = card.getBoundingClientRect();
      PLACEHOLDER.style.width = `${rect.width}px`;
      PLACEHOLDER.style.height = `${rect.height}px`;

      // Card keeps its place until moved
      slide(() => {
        card.before(PLACEHOLDER);
        card.classList.add("tier_hidden");
      });

      const ghost = card.querySelector(".tier_logo").cloneNode();
      ghost.className = "tier_ghost";
      document.body.appendChild(ghost);
      document.body.classList.add("tier_grabbing");
      pick(null);

      drag = { card, ghost, x: e.clientX, y: e.clientY, lastX: e.clientX, angle: 0, speed: 0 };
      swing();
    }

    drag.x = e.clientX;
    drag.y = e.clientY;

    // Placeholder in the tier or pool under the pointer
    const under = document.elementFromPoint(e.clientX, e.clientY);
    const row = under && under.closest(".tier_row");
    if (!row || !BOARD.contains(row)) {
      if (PLACEHOLDER.parentNode) slide(() => PLACEHOLDER.remove());
      return;
    }

    // Place by layout position, sliding cards would make it jump back and forth
    const items = row.querySelector(".tier_items");
    const box = items.getBoundingClientRect();
    const before = [...items.querySelectorAll(".tier_card:not(.tier_hidden)")].find((card) => {
      const left = box.left + card.offsetLeft - items.offsetLeft;
      const top = box.top + card.offsetTop - items.offsetTop;

      return e.clientY < top || (e.clientY < top + card.offsetHeight && e.clientX < left + card.offsetWidth / 2);
    });
    if (PLACEHOLDER.parentNode !== items || PLACEHOLDER.nextElementSibling !== (before || null)) {
      const entering = PLACEHOLDER.parentNode !== items;
      slide(() => items.insertBefore(PLACEHOLDER, before || null));

      // Grow into a new row
      if (entering) {
        PLACEHOLDER.animate([{ width: "0px", opacity: 0 }, { width: PLACEHOLDER.style.width, opacity: 1 }], {
          duration: 200,
          easing: "ease-in-out",
        });
      }
    }
  });

  // Drop into the placeholder, without one back to the pool
  function drop() {
    press = null;
    if (!drag) return;

    const card = drag.card;
    slide(() => {
      if (PLACEHOLDER.parentNode) {
        const row = PLACEHOLDER.closest(".tier_row");
        PLACEHOLDER.replaceWith(card);
        card.querySelector(".tier_select").value = row.dataset.tier;
      } else {
        POOL.appendChild(card);
        card.querySelector(".tier_select").value = "";
      }
      card.classList.remove("tier_hidden");
    });

    // Fly from the pointer to its place, the swing settles on the way
    const logo = card.querySelector(".tier_logo").getBoundingClientRect();
    card.animate(
      [
        { transform: `translate(${drag.x - 24 - logo.left}px, ${drag.y - 10 - logo.top}px) rotate(${drag.angle}deg)` },
        { transform: "none" },
      ],
      { duration: 350, easing: "ease-in-out" },
    );

    cancelAnimationFrame(drag.frame);
    drag.ghost.remove();
    document.body.classList.remove("tier_grabbing");
    drag = null;

    // Release over a link isn't a click
    suppressClick = true;
    setTimeout(() => (suppressClick = false), 0);
  }

  window.addEventListener("pointerup", drop);
  window.addEventListener("pointercancel", drop);

  // Tap a card, then tap a tier
  BOARD.addEventListener("click", (e) => {
    if (suppressClick) {
      e.preventDefault();
      return;
    }
    if (e.target.closest("select, button")) return;

    // Mouse click on a logo opens the engine, a tap picks it
    if (e.target.closest("a")) {
      if (lastPointer !== "touch") return;
      e.preventDefault();
    }

    const card = e.target.closest(".tier_card");
    if (card) {
      pick(picked === card ? null : card);
      return;
    }

    const row = e.target.closest(".tier_row");
    if (row && picked) {
      moveCard(picked, row);
      pick(null);
    }
  });

  // Move a card into the row of its select
  BOARD.addEventListener("change", (e) => {
    if (!e.target.classList.contains("tier_select")) return;

    moveCard(e.target.closest(".tier_card"), BOARD.querySelector(`.tier_row[data-tier="${e.target.value}"]`));
    pick(null);
  });
}
