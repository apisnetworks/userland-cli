<?php
// Reference for argument parsing: NUL-separated arguments on stdin, one line
// per argument with the JSON that Beacon's LocalClient would send for it.
//   php args.php /path/to/beacon < corpus
require __DIR__ . '/stubs.php';
load_beacon($argv[1]);
use apisnetworks\Beacon\Commands\EvalCommand;

$records = explode("\0", stream_get_contents(STDIN));
if (end($records) === '') {
    array_pop($records);
}
foreach ($records as $arg) {
    $value = EvalCommand::parseArgs($arg);
    $json = json_encode($value);
    echo false === $json ? 'ERR ' . json_last_error_msg() : $json, "\n";
}
