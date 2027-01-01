const CALC_FORM = document.querySelector(".b2b_calc");
const CALC_SAVING = document.querySelector(".b2b_calc_saving");
const CALC_TEXT = document.querySelector(".b2b_calc_text");
const PRIECO_PRICE = 2;

// Monthly cost with and without PriEco in front
function calculate() {
  const data = new FormData(CALC_FORM);
  const price = Number(data.get("price"));
  const searches = Math.max(0, Number(data.get("searches")));
  const share = Math.min(100, Math.max(0, Number(data.get("share")))) / 100;

  const before = (searches / 1000) * price;
  const after = (searches / 1000) * (share * PRIECO_PRICE + (1 - share) * price);
  const saving = before > 0 ? (before - after) / before : 0;

  CALC_SAVING.textContent = Math.round(saving * 100) + "% less";
  CALC_TEXT.textContent =
    "$" + Math.round(after).toLocaleString() + " a month instead of $" + Math.round(before).toLocaleString();
}

if (CALC_FORM) {
  CALC_FORM.addEventListener("input", calculate);
  calculate();
}
