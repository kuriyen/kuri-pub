// Opens the link this page was opened with. What comes after the `#` was sent
// to no one yet; it goes out once, when the person says so.
const link = location.hash.slice(1);
history.replaceState(null, '', location.pathname);
const button = document.getElementById('open');
const said = document.getElementById('said');
button.addEventListener('click', async () => {
  button.disabled = true;
  try {
    const answer = await fetch('/.kuri/open', { method: 'POST', body: link });
    if (answer.ok) {
      location.replace('/');
      return;
    }
    said.textContent = answer.status === 403
      ? 'This link was used already, or is more than two minutes old. Ask pub for a new one.'
      : 'It could not be opened. Ask pub for a new link.';
  } catch {
    said.textContent = 'There was no answer. Try again.';
    button.disabled = false;
  }
});
