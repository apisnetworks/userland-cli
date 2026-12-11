<?php
// Reference for output formats: one JSON value per input line, printed by
// Beacon's formatter of the given name, NUL-terminated.
//   php format.php /path/to/beacon php|json|bash < values
require __DIR__ . '/stubs.php';
load_beacon($argv[1]);
$class = '\\apisnetworks\\Beacon\\Formatter\\' . ucwords($argv[2]);
foreach (explode("\n", stream_get_contents(STDIN)) as $line) {
    if ($line === '') {
        continue;
    }
    try {
        $class::format(json_decode($line, true));
    } catch (\Throwable $e) {
        // e.g. the bash formatter given null
    }
    echo "\0";
}
