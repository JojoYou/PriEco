new ResizeObserver(() => {
  parent.postMessage({ priecoCseHeight: document.documentElement.scrollHeight }, "*");
}).observe(document.body);
