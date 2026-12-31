(() => {
  const origin = new URL(document.currentScript.src).origin;
  const query = new URLSearchParams(location.search).get("q") || "";

  for (const box of document.querySelectorAll("[data-prieco-cse]")) {
    const frame = document.createElement("iframe");
    frame.src = `${origin}/cse/${encodeURIComponent(box.dataset.priecoCse)}?embed=true&q=${encodeURIComponent(query)}`;
    frame.title = "Search";
    frame.style.cssText = "display:block;width:100%;height:600px;border:0";
    box.replaceChildren(frame);

    addEventListener("message", (event) => {
      if (event.origin === origin && event.source === frame.contentWindow && typeof event.data?.priecoCseHeight === "number") {
        frame.style.height = `${event.data.priecoCseHeight}px`;
      }
    });
  }
})();
