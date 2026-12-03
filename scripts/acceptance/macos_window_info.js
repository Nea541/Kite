ObjC.import('CoreGraphics');
ObjC.import('Foundation');

function run(argv) {
  if (argv.length !== 1) {
    throw new Error('usage: macos_window_info.js PID');
  }
  const pid = Number(argv[0]);
  const rows = $.CGWindowListCopyWindowInfo(
    $.kCGWindowListOptionAll,
    $.kCGNullWindowID
  );
  const result = [];
  for (let index = 0; index < rows.count; index += 1) {
    const row = rows.objectAtIndex(index);
    const ownerPid = Number(ObjC.unwrap(row.objectForKey('kCGWindowOwnerPID')));
    if (ownerPid !== pid) {
      continue;
    }
    const bounds = ObjC.deepUnwrap(row.objectForKey('kCGWindowBounds')) || {};
    result.push({
      window_id: Number(ObjC.unwrap(row.objectForKey('kCGWindowNumber'))),
      owner_pid: ownerPid,
      owner_name: String(ObjC.unwrap(row.objectForKey('kCGWindowOwnerName')) || ''),
      title: String(ObjC.unwrap(row.objectForKey('kCGWindowName')) || ''),
      layer: Number(ObjC.unwrap(row.objectForKey('kCGWindowLayer'))),
      onscreen:
        Number(ObjC.unwrap(row.objectForKey('kCGWindowIsOnscreen')) || 0) === 1,
      bounds: bounds,
    });
  }
  return JSON.stringify(result);
}
