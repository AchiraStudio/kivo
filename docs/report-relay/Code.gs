// Kivo report relay (Google Apps Script). Setup: see README.md next to this file.
//
// Kivo posts each bug report here; this script emails it to you and, if you set it up, opens an
// issue in a PRIVATE GitHub repository. The app never holds your password or token.

var DAILY_LIMIT = 80; // a personal Google account can email 100 recipients a day
var MAX_BYTES = 20000;
var KINDS = { bug: 'Bug', feature: 'Permintaan fitur', fix: 'Perbaikan' };

function doPost(e) {
  var report;
  try {
    var raw = (e && e.postData && e.postData.contents) || '';
    if (raw.length > MAX_BYTES) return reply(false, 'too large');
    report = JSON.parse(raw);
  } catch (err) {
    return reply(false, 'not JSON');
  }
  if (!report || !KINDS[report.kind] || typeof report.title !== 'string' || !report.title.trim()) {
    return reply(false, 'not a report');
  }

  var lock = LockService.getScriptLock();
  lock.waitLock(20000);
  try {
    if (!underDailyLimit()) return reply(false, 'daily limit');
    deliver(report);
    return reply(true);
  } finally {
    lock.releaseLock();
  }
}

function deliver(report) {
  var subject = '[Kivo ' + KINDS[report.kind] + '] ' + oneLine(report.title, 120) + (report.store ? ' | ' + oneLine(report.store, 60) : '');
  var body = [
    String(report.details || '(tanpa detail)').slice(0, 4000),
    '',
    '---',
    'Toko: ' + oneLine(report.store, 60),
    'Versi: ' + oneLine(report.app_version, 20) + ' (' + oneLine(report.platform, 20) + ')',
    'Sumber: ' + oneLine(report.source, 20) + (report.provider ? ' / ' + oneLine(report.provider, 20) : ''),
    'Dibuat: ' + oneLine(report.created_at, 40),
    'Terjadi: ' + (Number(report.count) || 1) + ' kali',
    'ID: ' + oneLine(report.id, 40),
  ].join('\n');

  var properties = PropertiesService.getScriptProperties();
  var to = properties.getProperty('REPORT_TO') || Session.getEffectiveUser().getEmail();
  MailApp.sendEmail(to, subject, body);

  // Optional. The report is already in your inbox, so a GitHub problem must not make Kivo resend it.
  try {
    openIssue(properties, subject, body);
  } catch (err) {
    console.warn('GitHub issue not created: ' + err);
  }
}

function openIssue(properties, title, body) {
  var repo = properties.getProperty('GITHUB_REPO');
  var token = properties.getProperty('GITHUB_TOKEN');
  if (!repo || !token) return;
  var headers = { Authorization: 'Bearer ' + token, Accept: 'application/vnd.github+json' };
  var info = JSON.parse(UrlFetchApp.fetch('https://api.github.com/repos/' + repo, { headers: headers }).getContentText());
  // Reports can hold shop details: never publish them.
  if (info.private !== true) throw new Error(repo + ' is not private');
  UrlFetchApp.fetch('https://api.github.com/repos/' + repo + '/issues', {
    method: 'post',
    contentType: 'application/json',
    headers: headers,
    // A zero-width space keeps "@name" in a report from notifying a real GitHub user.
    payload: JSON.stringify({ title: title.replace(/@/g, '@\u200b'), body: '```\n' + body.replace(/```/g, "'''") + '\n```' }),
  });
}

function underDailyLimit() {
  var properties = PropertiesService.getScriptProperties();
  var key = 'count-' + new Date().toISOString().slice(0, 10);
  var used = Number(properties.getProperty(key)) || 0;
  if (used >= DAILY_LIMIT) return false;
  properties.getKeys().forEach(function (name) {
    if (name.indexOf('count-') === 0 && name !== key) properties.deleteProperty(name);
  });
  properties.setProperty(key, String(used + 1));
  return true;
}

function oneLine(value, max) {
  return String(value || '').replace(/[\r\n]+/g, ' ').slice(0, max);
}

function reply(ok, error) {
  return ContentService.createTextOutput(JSON.stringify(ok ? { ok: true } : { ok: false, error: error })).setMimeType(
    ContentService.MimeType.JSON,
  );
}
