const SETUP_FORM = document.querySelector(".b2b_setup");
const SETUP_COMMANDS = document.querySelectorAll(".b2b_setup_command");
const SETUP_URL = "https://prieco.net/mcp?a=YOUR_KEY";

// Server address with the typed key, or without any key
function fillCommands() {
  const key = SETUP_FORM.elements.key.value.trim();
  const noKey = SETUP_FORM.elements.no_key.checked;
  const url = noKey
    ? "https://prieco.net/mcp"
    : "https://prieco.net/mcp?a=" + (key ? encodeURIComponent(key) : "YOUR_KEY");
  SETUP_FORM.elements.key.disabled = noKey;

  SETUP_COMMANDS.forEach((command) => {
    command.textContent = command.dataset.template.replace(SETUP_URL, url);
  });
}

if (SETUP_FORM) {
  SETUP_COMMANDS.forEach((command) => {
    command.dataset.template = command.textContent;
  });
  SETUP_FORM.addEventListener("input", fillCommands);
  SETUP_FORM.addEventListener("submit", (event) => event.preventDefault());
}
