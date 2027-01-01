const TRY_FORM = document.querySelector(".b2b_try");
const TRY_URL = document.querySelector(".b2b_url");
const TRY_BOX = document.querySelector(".b2b_try_box");
const TRY_MENU = document.querySelector(".b2b_menu");
const TRY_STATUS = document.querySelector(".b2b_menu_status");
const TRY_OUTPUT = document.querySelector(".b2b_output");

// Request URL of the form
function requestUrl() {
  const params = new URLSearchParams(new FormData(TRY_FORM));
  if (params.get("type") === "web") params.delete("type");

  return "/api?" + params.toString();
}

if (TRY_FORM) {
  // Show the request as it is typed
  TRY_FORM.addEventListener("input", () => {
    TRY_URL.textContent = "https://prieco.net" + requestUrl();
  });

  // Search in place and open the menu with the JSON
  TRY_FORM.addEventListener("submit", async (event) => {
    event.preventDefault();
    TRY_MENU.hidden = false;
    TRY_STATUS.textContent = "Searching...";
    TRY_OUTPUT.textContent = "";

    try {
      const response = await fetch(requestUrl());
      const body = await response.json();
      TRY_STATUS.textContent = response.ok
        ? response.status + " · " + body.length + " results"
        : response.status + " · " + response.statusText;
      TRY_OUTPUT.textContent = JSON.stringify(body, null, 2);
      TRY_OUTPUT.scrollTop = 0;
    } catch (error) {
      TRY_STATUS.textContent = "Request failed";
      TRY_OUTPUT.textContent = error.message;
    }
  });

  // Close with the button, Escape or a click outside
  document.querySelector(".b2b_menu_close").addEventListener("click", () => {
    TRY_MENU.hidden = true;
  });
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape") TRY_MENU.hidden = true;
  });
  document.addEventListener("click", (event) => {
    if (!TRY_BOX.contains(event.target)) TRY_MENU.hidden = true;
  });
}
