// Opens the link this page was opened with. What comes after the `#` was sent
// to no one yet; it goes out once, when the person says so. What stands
// after a `.` in it is a ticket this browser pairs with: that goes to no
// server, only on to the candidate, after the `#` as any page is given one.
const [link, ticket] = location.hash.slice(1).split('.', 2);
history.replaceState(null, '', location.pathname);
const button = document.getElementById('open');
const said = document.getElementById('said');
// Until now a press would have done nothing.
button.disabled = false;
button.addEventListener('click', async () => {
  button.disabled = true;
  try {
    const answer = await fetch('/.kuri/open', { method: 'POST', body: link });
    if (answer.ok) {
      location.replace(ticket ? `/#${ticket}` : '/');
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
