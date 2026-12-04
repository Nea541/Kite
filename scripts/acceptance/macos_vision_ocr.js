ObjC.import('Foundation');
ObjC.import('Vision');

function run(argv) {
  if (argv.length !== 1) {
    return JSON.stringify({
      passed: false,
      error: 'usage: macos_vision_ocr.js IMAGE',
    });
  }
  const url = $.NSURL.fileURLWithPath(argv[0]);
  const request = $.VNRecognizeTextRequest.alloc.init;
  request.recognitionLevel = $.VNRequestTextRecognitionLevelFast;
  request.usesLanguageCorrection = true;
  const handler = $.VNImageRequestHandler.alloc.initWithURLOptions(url, $());
  const error = $();
  const passed = handler.performRequestsError(
    $.NSArray.arrayWithObject(request),
    error
  );
  if (!passed) {
    return JSON.stringify({
      passed: false,
      engine: 'apple-vision',
      error: String(ObjC.unwrap(error.localizedDescription) || 'Vision failed'),
    });
  }
  const observations = [];
  for (let index = 0; index < request.results.count; index += 1) {
    const observation = request.results.objectAtIndex(index);
    const candidate = observation.topCandidates(1).objectAtIndex(0);
    observations.push({
      text: String(candidate.string.js || ''),
      confidence: Number(candidate.confidence),
    });
  }
  return JSON.stringify({
    passed: true,
    engine: 'apple-vision',
    observations,
    text: observations.map((row) => row.text).join('\n'),
  });
}
