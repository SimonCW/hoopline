import { test, expect } from './fixtures.js';

// Booking must work when JavaScript does not load (see AGENTS.md).
test.use({ javaScriptEnabled: false });

const bookings = (app, userId) => app.query(
  'SELECT slot_id, is_waitlist FROM bookings WHERE hex(user_id) = ? ORDER BY slot_id',
  [userId.toString(16).padStart(32, '0').toUpperCase()],
);

test('a member signs in by exact name, books, and cancels through the confirmation page', async ({ app, page }) => {
  await page.goto('/');
  // Playwright text locators skip <noscript>, so read the paragraph directly.
  const notice = page.locator('noscript > p.request-error');
  await expect(notice).toBeVisible();
  await expect(notice).toContainText('Booking works without JavaScript.');
  await expect(notice).toContainText('the refresh button');

  // A partial name does not sign in. The error page links back.
  await page.getByLabel('Your name').fill('Scenario Al');
  await page.getByRole('button', { name: 'Continue', exact: true }).click();
  await expect(page.getByText('Type your name exactly as it is saved')).toBeVisible();
  await page.getByRole('link', { name: 'Back to slots' }).click();

  await page.getByLabel('Your name').fill('scenario alice');
  await page.getByRole('button', { name: 'Continue', exact: true }).click();
  await expect(page).toHaveURL(/\/slots$/);
  await expect(page.locator('.identity-name')).toHaveText('Scenario Alice');
  // Controls that need JavaScript are hidden.
  await expect(page.getByRole('button', { name: 'Refresh slots' })).toBeHidden();
  await expect(page.getByLabel('Choose a theme')).toBeHidden();

  const card = page.locator('#slot-1');
  await expect(card.getByTestId('booking-status')).toHaveText('15 spots left');
  await card.getByRole('button', { name: 'Sign Up', exact: true }).click();
  await expect(page).toHaveURL(/\/slots#slot-1$/);
  await expect(card.getByTestId('booking-status')).toHaveText('Confirmed 🏀');
  expect(await bookings(app, 1001)).toEqual([{ slot_id: 1, is_waitlist: 0 }]);

  // Cancel opens a confirmation page. "Keep booking" changes nothing.
  await card.getByRole('button', { name: 'Cancel booking' }).click();
  // A GET form without fields adds an empty query.
  await expect(page).toHaveURL(/\/slots\/1\/cancel\??$/);
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Cancel your booking for Mon, 7 Jan · 20:00–22:00 at Luisen?');
  await page.getByRole('link', { name: 'Keep booking' }).click();
  await expect(page).toHaveURL(/\/slots#slot-1$/);
  await expect(card.getByTestId('booking-status')).toHaveText('Confirmed 🏀');
  expect(await bookings(app, 1001)).toEqual([{ slot_id: 1, is_waitlist: 0 }]);

  await card.getByRole('button', { name: 'Cancel booking' }).click();
  await page.getByRole('button', { name: 'Cancel booking' }).click();
  await expect(page).toHaveURL(/\/slots#slot-1$/);
  await expect(card.getByTestId('booking-status')).toHaveText('15 spots left');

  // Check the saved roster, on a fresh page load and in the database.
  await page.goto('/slots');
  await expect(page.locator('#slot-1').getByTestId('booking-status')).toHaveText('15 spots left');
  expect(await bookings(app, 1001)).toEqual([]);
  const history = await app.query(
    "SELECT kind FROM activity_log WHERE subject_user_id = x'000000000000000000000000000003e9' ORDER BY id",
  );
  expect(history.map(row => row.kind)).toEqual(['booking.signed_up', 'booking.cancelled']);
});

test('an admin without JavaScript can add and remove a member', async ({ app, page }) => {
  await page.goto('/');
  await page.getByLabel('Your name').fill('Scenario Admin');
  await page.getByRole('button', { name: 'Continue', exact: true }).click();
  await page.getByRole('link', { name: 'Admin UI' }).click();
  await page.getByLabel('Password', { exact: true }).fill('admin');
  await page.getByRole('button', { name: 'Enter admin UI' }).click();
  await expect(page.locator('.admin-bar')).toContainText('Admin mode');

  const card = page.locator('#slot-2');
  await card.locator('.admin-add > summary').click();
  await card.getByLabel('Member', { exact: true }).selectOption({ label: 'Scenario Bob' });
  await card.getByLabel('List', { exact: true }).selectOption('players');
  await card.getByRole('button', { name: 'Add member' }).click();
  await expect(page).toHaveURL(/\/slots#slot-2$/);
  await card.locator('.roster > summary').click();
  await expect(card.getByTestId('player-row').locator('.member-name')).toHaveText(['Scenario Bob']);
  expect(await bookings(app, 1002)).toEqual([{ slot_id: 2, is_waitlist: 0 }]);

  await card.getByRole('button', { name: 'Remove Scenario Bob' }).click();
  await expect(page).toHaveURL(/\/slots#slot-2$/);
  expect(await bookings(app, 1002)).toEqual([]);
});
