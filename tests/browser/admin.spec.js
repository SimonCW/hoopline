import { test, expect } from '../scenarios/fixtures.js';
import { randomUUID } from 'node:crypto';
import AxeBuilder from '@axe-core/playwright';

async function enterAdmin(page) {
  await page.goto('/slots');
  await page.getByRole('link', { name: 'Admin UI' }).click();
  await expect(page.getByLabel('Password')).toBeFocused();
  await page.getByLabel('Password').fill('admin');
  await page.getByRole('button', { name: 'Enter admin UI' }).click();
  await expect(page.getByRole('button', { name: 'Leave Admin' })).toBeVisible();
}

async function createMembers(page, count) {
  const names = Array.from({ length: count }, () => `Admin test ${randomUUID()}`);
  for (const name of names) {
    await page.goto('/');
    await page.locator('#new-member > summary').click();
    await page.getByLabel('New member name').fill(name);
    await page.getByRole('button', { name: 'Create and continue' }).click();
    await page.getByRole('button', { name: 'Log out' }).click();
  }
  return names;
}

const addedTo = {
  players: 'Member added to the player list.',
  waitlist: 'Member added to the waitlist.',
};

// Type part of the unique ID, select the suggestion, and submit the hidden member ID.
// `list` is where the app must place the member.
async function addThroughSearch(card, name, list) {
  if (!(await card.locator('.admin-add').evaluate(details => details.open))) {
    await card.locator('.admin-add > summary').click();
  }
  const search = card.getByRole('combobox', { name: 'Member' });
  await search.fill(name.slice(11, 19));
  await card.getByRole('option', { name }).click();
  await expect(search).toHaveValue(name);
  const form = await card.locator('.admin-add-form').elementHandle();
  await card.getByRole('button', { name: 'Add member' }).click();
  // Wait for the new card. The old card can show feedback from an earlier add.
  await expect.poll(() => form.evaluate(node => node.isConnected)).toBe(false);
  await expect(card.locator('[data-feedback]')).toHaveText(addedTo[list]);
}

test('admin mode adds and reorders waitlisted members', async ({ page, context, baseURL, app }) => {
  // The first game has one place. Later adds go to the waitlist.
  await app.seed('UPDATE slots SET max_players = 1 WHERE id = 1');
  const [player, ...names] = await createMembers(page, 3);
  await context.addCookies([{ name: 'user_id', value: '00000000-0000-0000-0000-000000000001', url: baseURL }]);
  await enterAdmin(page);
  await expect(page.getByText('Admin mode', { exact: true }).last()).toBeVisible();
  const card = page.getByTestId('slot-card').first();
  await expect(card.locator('select[name="list"]')).toHaveCount(0);

  await addThroughSearch(card, player, 'players');
  await addThroughSearch(card, names[0], 'waitlist');
  await addThroughSearch(card, names[1], 'waitlist');
  await card.locator('.roster > summary').click();
  const rows = card.getByTestId('waitlist-row');
  await expect(rows.locator('.member-name')).toHaveText(names);
  await rows.last().getByRole('button', { name: /Move .* up/ }).click();
  await expect(rows.locator('.member-name')).toHaveText([names[1], names[0]]);
  for (let count = 0; count < 2; count += 1) {
    page.once('dialog', dialog => dialog.accept());
    await rows.first().getByRole('button', { name: 'Remove' }).click();
    await expect(card.locator('[data-feedback]')).toHaveText('Player removed. The waitlist has been updated.');
    await expect(rows).toHaveCount(1 - count);
  }
  await expect(rows).toHaveCount(0);
  const results = await new AxeBuilder({ page }).analyze();
  expect(results.violations).toEqual([]);
});

test('admin adds a member through the name search', async ({ page, context, baseURL }) => {
  const names = await createMembers(page, 2);
  await context.addCookies([{ name: 'user_id', value: '00000000-0000-0000-0000-000000000001', url: baseURL }]);
  await enterAdmin(page);
  const cards = page.getByTestId('slot-card');
  // One combobox per card, each with its own IDs.
  const ids = await page.locator('.admin-add [role="combobox"]').evaluateAll(inputs => inputs.map(input => [
    input.id, input.getAttribute('aria-controls'), input.getAttribute('aria-describedby'),
  ]));
  expect(ids.length).toBe(await cards.count());
  expect(ids.length).toBeGreaterThan(1);
  expect(new Set(ids.flat()).size).toBe(ids.length * 3);
  await expect(page.locator('select[data-search-fallback]').first()).toBeHidden();

  const card = cards.first();
  await card.locator('.admin-add > summary').click();
  const search = card.getByRole('combobox', { name: 'Member' });
  // Typed text without a selected suggestion is not submitted.
  await search.fill(names[0]);
  await expect(card.getByRole('option', { name: names[0] })).toBeVisible();
  await card.getByRole('button', { name: 'Add member' }).click();
  expect(await search.evaluate(input => input.validity.valid)).toBe(false);
  await expect(card.locator('[data-feedback]')).toHaveCount(0);
  await card.getByRole('option', { name: names[0] }).click();
  await expect(card.getByRole('status').filter({ hasText: `${names[0]} selected` })).toBeVisible();
  const memberId = await card.locator('input[type="hidden"][name="user_id"]').inputValue();
  expect(memberId).toMatch(/^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/);
  await card.getByRole('button', { name: 'Add member' }).click();
  await expect(card.locator('[data-feedback]')).toHaveText('Member added to the player list.');

  // The swapped card gets a new combobox. Added members are no longer suggested.
  await card.locator('.admin-add > summary').click();
  await card.getByRole('combobox', { name: 'Member' }).fill(names[0]);
  await expect(card.getByRole('option', { name: names[0] })).toHaveCount(0);
  await addThroughSearch(card, names[1], 'players');

  // Check the saved roster after a fresh page load.
  await page.reload();
  const saved = page.getByTestId('slot-card').first();
  await saved.locator('.roster > summary').click();
  await expect(saved.getByTestId('player-row').locator('.member-name')).toContainText(names);
  const results = await new AxeBuilder({ page }).analyze();
  expect(results.violations).toEqual([]);
});

test('admin can edit a game and the recurring release setting', async ({ page, context, baseURL }) => {
  await context.addCookies([{ name: 'user_id', value: '00000000-0000-0000-0000-000000000001', url: baseURL }]);
  await enterAdmin(page);
  await page.getByRole('link', { name: 'Edit this game' }).first().click();
  const venue = page.getByLabel('Location');
  const original = await venue.inputValue();
  await venue.fill(`${original} test`);
  await page.getByLabel('Maps link (optional)').fill('https://example.com/game-map');
  const start = await page.getByLabel('Time', { exact: true }).inputValue();
  await expect(page.getByLabel('Length in minutes')).toHaveValue('120');
  await page.getByLabel('Length in minutes').fill('105');
  const [hours, minutes] = start.split(':').map(Number);
  const endMinutes = (hours * 60 + minutes + 105) % (24 * 60);
  const end = `${String(Math.floor(endMinutes / 60)).padStart(2, '0')}:${String(endMinutes % 60).padStart(2, '0')}`;
  const keep = page.getByLabel('Keep all bookings');
  if (await keep.count()) await keep.check();
  await page.getByRole('button', { name: 'Save game' }).click();
  await expect(page).toHaveURL(/\/slots$/);
  await expect(page.getByText('Changed game').first()).toBeVisible();
  await expect(page.getByRole('heading', { level: 3, name: `${start}–${end}` })).toHaveCount(1);
  const map = page.getByRole('link', { name: `${original} test (opens map in a new tab)` });
  await expect(map).toHaveAttribute('href', 'https://example.com/game-map');
  await expect(map).toHaveAttribute('target', '_blank');
  await page.getByRole('link', { name: 'Edit recurring schedule' }).click();
  await expect(page.getByRole('heading', { name: 'Recurring schedule' })).toBeVisible();
  const schedule = page.locator('form').filter({ has: page.getByLabel('Maps link (optional)') }).first();
  const scheduleMap = schedule.getByLabel('Maps link (optional)');
  const originalMap = await scheduleMap.inputValue();
  await scheduleMap.fill('https://example.com/schedule-map');
  await Promise.all([page.waitForEvent('load'), schedule.getByRole('button', { name: /^Save / }).click()]);
  await expect(scheduleMap).toHaveValue('https://example.com/schedule-map');
  await scheduleMap.fill(originalMap);
  await Promise.all([page.waitForEvent('load'), schedule.getByRole('button', { name: /^Save / }).click()]);
  await expect(scheduleMap).toHaveValue(originalMap);
  const release = page.getByLabel('Sunday release time in Berlin');
  await expect(release).toHaveValue('19:00');
  await release.fill('19:05');
  await Promise.all([page.waitForEvent('load'), page.getByRole('button', { name: 'Save release time' }).click()]);
  await expect(release).toHaveValue('19:05');
  await release.fill('19:00');
  await Promise.all([page.waitForEvent('load'), page.getByRole('button', { name: 'Save release time' }).click()]);
  await expect(release).toHaveValue('19:00');
  const accessibility = await new AxeBuilder({ page }).analyze();
  expect(accessibility.violations).toEqual([]);
});

test('admin renames and deletes a member from the member pages', async ({ page, context, baseURL }) => {
  const [first, second] = await createMembers(page, 2);
  await context.addCookies([{ name: 'user_id', value: '00000000-0000-0000-0000-000000000001', url: baseURL }]);
  await enterAdmin(page);
  await page.getByRole('link', { name: 'Manage members' }).click();
  await expect(page.getByRole('heading', { level: 1, name: 'Members' })).toBeVisible();
  await page.getByRole('link', { name: first, exact: true }).click();
  await expect(page.getByRole('heading', { level: 1, name: first })).toBeVisible();

  // A taken name shows the error inside the form and keeps the input.
  const name = page.getByLabel('New name');
  await expect(name).toHaveValue(first);
  await name.fill(second.toUpperCase());
  await page.getByRole('button', { name: 'Save name' }).click();
  const error = page.getByRole('alert').filter({ hasText: 'Another member already has this name.' });
  await expect(error).toBeFocused();
  await expect(name).toHaveValue(second.toUpperCase());

  const renamed = `${first} renamed`;
  await name.fill(renamed);
  await page.getByRole('button', { name: 'Save name' }).click();
  await expect(page.getByRole('heading', { level: 1, name: renamed })).toBeVisible();
  await expect(page.getByRole('status').filter({ hasText: 'The name is saved.' })).toBeFocused();
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);

  // "Keep member" returns without a change.
  await page.getByRole('link', { name: `Delete ${renamed}` }).click();
  await expect(page.getByRole('heading', { level: 1, name: `Delete ${renamed}?` })).toBeVisible();
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  await page.getByRole('link', { name: 'Keep member' }).click();
  await expect(page.getByRole('heading', { level: 1, name: renamed })).toBeVisible();

  await page.getByRole('link', { name: `Delete ${renamed}` }).click();
  await page.getByRole('button', { name: `Delete ${renamed}` }).click();
  await expect(page).toHaveURL(/\/admin\/members\?deleted=1$/);
  await expect(page.getByRole('status').filter({ hasText: 'The member is deleted.' })).toBeFocused();
  await expect(page.getByRole('link', { name: renamed, exact: true })).toHaveCount(0);
  await expect(page.getByRole('link', { name: second, exact: true })).toBeVisible();
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
});

test('admin generates open games from the schedule page', async ({ page, context, baseURL }) => {
  await context.addCookies([{ name: 'user_id', value: '00000000-0000-0000-0000-000000000001', url: baseURL }]);
  await enterAdmin(page);
  await expect(page.getByRole('button', { name: 'Generate open games' })).toHaveCount(0);
  await page.getByRole('link', { name: 'Edit recurring schedule' }).click();
  await expect(page.getByRole('heading', { name: 'Recurring schedule' })).toBeVisible();
  await Promise.all([
    page.waitForURL(/\/admin\/schedule\?created=\d+#generation-result$/),
    page.getByRole('button', { name: 'Generate open games' }).click(),
  ]);
  await expect(page.getByRole('status').filter({ hasText: /^Created \d+ games?\./ })).toBeVisible();
  // The post answered with a redirect, so a reload does not post again.
  const posts = [];
  page.on('request', request => { if (request.method() === 'POST') posts.push(request.url()); });
  await page.reload();
  await expect(page.getByRole('status').filter({ hasText: /^Created \d+ games?\./ })).toBeVisible();
  expect(posts).toEqual([]);
  await expect(page.getByRole('heading', { name: 'Recurring schedule' })).toBeVisible();
  const results = await new AxeBuilder({ page }).analyze();
  expect(results.violations).toEqual([]);
});

test('password controls admin access and leave keeps the member', async ({ page, context, baseURL }) => {
  await context.addCookies([{ name: 'user_id', value: '00000000-0000-0000-0000-000000000002', url: baseURL }]);
  await page.goto('/slots');
  await expect(page.getByText('Admin mode', { exact: true })).toHaveCount(0);
  await page.getByRole('link', { name: 'Admin UI' }).click();
  await page.getByLabel('Password').fill('wrong');
  await page.getByRole('button', { name: 'Enter admin UI' }).click();
  await expect(page.getByRole('alert').filter({ hasText: 'Incorrect password' })).toBeVisible();
  await page.getByLabel('Password').fill('admin');
  await page.getByRole('button', { name: 'Enter admin UI' }).click();
  await expect(page.locator('.identity-name')).toContainText('| Admin');
  const session = (await context.cookies()).find(cookie => cookie.name === 'admin_session');
  expect(session.httpOnly).toBe(true);
  expect(session.sameSite).toBe('Lax');
  expect(session.expires - Date.now() / 1000).toBeGreaterThan(43100);
  await page.getByRole('button', { name: 'Leave Admin' }).click();
  await expect(page.getByRole('link', { name: 'Admin UI' })).toBeVisible();
  await expect(page.locator('.identity-name')).not.toContainText('| Admin');
  await page.goto('/admin/schedule');
  await expect(page.getByText('admin access required')).toBeVisible();
});

test('members find Admin UI in the footer and admins see Leave Admin at the top', async ({ page, context, baseURL }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await context.addCookies([{ name: 'user_id', value: '00000000-0000-0000-0000-000000000001', url: baseURL }]);
  await page.goto('/slots');
  const adminLink = page.getByRole('link', { name: 'Admin UI' });
  await expect(adminLink).toHaveCount(1);
  await expect(page.locator('footer').getByRole('link', { name: 'Admin UI' })).toHaveCount(1);
  await expect(page.locator('#slots-content').getByRole('link', { name: 'Admin UI' })).toHaveCount(0);
  const firstCard = await page.getByTestId('slot-card').first().boundingBox();
  expect(firstCard.y).toBeLessThan(150);
  await enterAdmin(page);
  await expect(page.getByRole('link', { name: 'Admin UI' })).toHaveCount(0);
  const bar = page.locator('.admin-bar');
  await expect(bar).toContainText('Admin mode');
  const leave = bar.getByRole('button', { name: 'Leave Admin' });
  await expect(leave).toBeInViewport();
  const box = await leave.boundingBox();
  expect(box.y + box.height).toBeLessThanOrEqual(844);
  expect(box.height).toBeGreaterThanOrEqual(44);
});

test('a stale password form cannot change the newly selected member', async ({ page, context, baseURL }) => {
  await context.addCookies([{ name: 'user_id', value: '00000000-0000-0000-0000-000000000001', url: baseURL }]);
  await page.goto('/admin/login');
  await context.addCookies([{ name: 'user_id', value: '00000000-0000-0000-0000-000000000002', url: baseURL }]);
  await page.getByLabel('Password').fill('admin');
  await page.getByRole('button', { name: 'Enter admin UI' }).click();
  await expect(page.getByText('Your selected name changed. Refresh slots before booking.')).toBeVisible();
  expect((await context.cookies()).find(cookie => cookie.name === 'admin_session')).toBeUndefined();
});

test('failed attempts for one member do not lock another out', async ({ page, context, baseURL, app }) => {
  await page.goto('/');
  await page.locator('#new-member > summary').click();
  await page.getByLabel('New member name').fill(`Login test ${randomUUID()}`);
  await page.getByRole('button', { name: 'Create and continue' }).click();
  await page.getByRole('link', { name: 'Admin UI' }).click();
  for (let i = 0; i < 4; i += 1) {
    await page.getByLabel('Password').fill('wrong');
    await page.getByRole('button', { name: 'Enter admin UI' }).click();
    await expect(page.getByText('Incorrect password.')).toBeVisible();
  }
  const id = (await context.cookies()).find(cookie => cookie.name === 'user_id').value;
  // Preserve the member lockout while resetting the per-IP process window.
  await app.seed(
    'INSERT INTO admin_login_failures (user_id, attempted_at) SELECT id, ? FROM users WHERE lower(hex(id)) = ?',
    [Date.parse('2030-01-07T12:00:00Z') / 1000, id.replaceAll('-', '')],
  );
  await page.getByLabel('Password').fill('admin');
  await page.getByRole('button', { name: 'Enter admin UI' }).click();
  await expect(page.getByText(/Too many attempts for this member/)).toBeVisible();
  await context.addCookies([{ name: 'user_id', value: '00000000-0000-0000-0000-000000000002', url: baseURL }]);
  await enterAdmin(page);
});
