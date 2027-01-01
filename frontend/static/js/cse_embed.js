(() => {
  const origin = new URL(document.currentScript.src).origin;
  const query = new URLSearchParams(location.search).get("q") || "";

  const style = document.createElement("style");
  style.textContent = ":where([data-prieco-cse] iframe){display:block;width:100%;height:600px;border:0}";
  document.head.append(style);

  for (const box of document.querySelectorAll("[data-prieco-cse]")) {
    const frame = document.createElement("iframe");
    frame.src = `${origin}/cse/${encodeURIComponent(box.dataset.priecoCse)}?embed=true&q=${encodeURIComponent(query)}`;
    frame.title = "Search";
    box.replaceChildren(frame);

    addEventListener("message", (event) => {
      if (event.origin === origin && event.source === frame.contentWindow && typeof event.data?.priecoCseHeight === "number") {
        frame.style.height = `${event.data.priecoCseHeight}px`;
      }
    });
  }
})();
