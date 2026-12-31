import { test, expect } from './fixtures.js';

// The scenario clock is frozen at 2030-01-07T12:00:00Z, which is 13:00 in Berlin.
const CANCELLED_AT = 'Mon, 07 Jan 2030 · 13:00';

test('a cancellation is public on the game card and goes away after a new signup', async ({ app }) => {
  const alice = await app.newActor('Scenario Alice');
  const bob = await app.newActor('Scenario Bob');
  const section = alice.page.locator('#cancellations-1');
  const card = alice.page.locator('#slot-1');

  // Nobody has cancelled yet, so the card has no section at all.
  await expect(section).toHaveCount(0);

  await card.getByRole('button', { name: 'Sign Up', exact: true }).click();
  await expect(card.getByTestId('booking-status')).toHaveText('Confirmed 🏀');

  alice.page.once('dialog', dialog => dialog.accept());
  await card.getByRole('button', { name: 'Cancel booking' }).click();
  await expect(card.getByTestId('booking-status')).toHaveText('15 spots left');

  // The HTMX card swap already carries the new entry.
  await expect(section).toHaveCount(1);
  await expect(section.locator('summary')).toContainText('Cancellations');
  await expect(section.locator('summary')).toContainText('1 cancellation');
  await expect(section).not.toHaveAttribute('open', '');
  await section.locator('summary').click();
  const row = section.getByTestId('cancellation-row');
  await expect(row).toHaveCount(1);
  await expect(row.locator('.member-name')).toHaveText('Scenario Alice');
  await expect(row.locator('.cancellation-time')).toHaveText(CANCELLED_AT);

  // Another member sees the same entry on a fresh page load.
  await bob.page.goto('/slots');
  const bobSection = bob.page.locator('#cancellations-1');
  await expect(bobSection.locator('summary')).toContainText('1 cancellation');
  await bobSection.locator('summary').click();
  await expect(bobSection.getByTestId('cancellation-row').locator('.member-name'))
    .toHaveText('Scenario Alice');

  // The open section stays open across an HTMX refresh of the cards.
  await bob.page.getByRole('button', { name: 'Refresh slots' }).click();
  await expect(bob.page.locator('#cancellations-1')).toHaveAttribute('open', '');

  // A new signup for the same game removes the entry again.
  await card.getByRole('button', { name: 'Sign Up', exact: true }).click();
  await expect(card.getByTestId('booking-status')).toHaveText('Confirmed 🏀');
  await expect(alice.page.locator('#cancellations-1')).toHaveCount(0);
  await bob.page.goto('/slots');
  await expect(bob.page.locator('#cancellations-1')).toHaveCount(0);
});

test('a waitlist departure stays private', async ({ app }) => {
  // Fill all 15 player places, so that Alice can only take a waitlist place.
  await app.seed(`INSERT INTO bookings (slot_id, user_id, position, is_waitlist)
     SELECT 1, id, rowid, 0 FROM users
     WHERE name LIKE 'Seed Player%' OR name = 'Scenario Bob'`);
  const alice = await app.newActor('Scenario Alice');
  const card = alice.page.locator('#slot-1');
  await card.getByRole('button', { name: 'Join Waitlist' }).click();
  await expect(card.getByTestId('booking-status')).toHaveText('Waitlist #1');

  alice.page.once('dialog', dialog => dialog.accept());
  await card.getByRole('button', { name: 'Cancel booking' }).click();
  await expect(card.getByTestId('booking-status')).toHaveText('Full · waitlist 0/5');
  await expect(alice.page.locator('#cancellations-1')).toHaveCount(0);

  const logged = await app.query(
    "SELECT kind FROM activity_log WHERE kind = 'booking.cancelled'",
  );
  expect(logged).toHaveLength(1);
});

test.describe('without JavaScript', () => {
  test.use({ javaScriptEnabled: false });

  test('a cancellation shows up after the redirect', async ({ page }) => {
    await page.goto('/');
    await page.getByLabel('Your name').fill('scenario alice');
    await page.getByRole('button', { name: 'Continue', exact: true }).click();
    await expect(page).toHaveURL(/\/slots$/);

    const card = page.locator('#slot-1');
    await card.getByRole('button', { name: 'Sign Up', exact: true }).click();
    await expect(card.getByTestId('booking-status')).toHaveText('Confirmed 🏀');

    await card.getByRole('button', { name: 'Cancel booking' }).click();
    await page.getByRole('button', { name: 'Cancel booking' }).click();
    await expect(page).toHaveURL(/\/slots#slot-1$/);

    const section = page.locator('#cancellations-1');
    await expect(section.locator('summary')).toContainText('1 cancellation');
    await expect(section.getByTestId('cancellation-row').locator('.member-name'))
      .toHaveText('Scenario Alice');
    await expect(section.getByTestId('cancellation-row').locator('.cancellation-time'))
      .toHaveText(CANCELLED_AT);
  });
});
