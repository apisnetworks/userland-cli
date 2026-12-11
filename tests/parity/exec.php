<?php
// Reference client: Beacon's argument parser, LocalClient and formatters
// wired together the way `beacon exec` does.
//   php exec.php /path/to/beacon /path/to/LocalClient.php SOCKET FORMAT SERVICE [ARGS...]
// stdout: the formatted result.  stderr: getMessages() lines, then
// "ERROR: ..." per line of the exception message.  Exit status 1 on failure.
require __DIR__ . '/stubs.php';
load_beacon($argv[1]);
require $argv[2];
use apisnetworks\Beacon\Commands\EvalCommand;

[$socket, $format, $service] = [$argv[3], $argv[4], $argv[5]];
$vars = array_slice($argv, 6);
$args = array_map(fn($x) => EvalCommand::parseArgs($x), $vars);
$method = str_replace([':', '-'], '_', $service);
$client = new \apisnetworks\Beacon\LocalClient($socket);
try {
    $result = $client->__call($method, $args);
} catch (\Throwable $e) {
    foreach ($client->getMessages() as $line) {
        fwrite(STDERR, $line . PHP_EOL);
    }
    foreach (explode(PHP_EOL, $e->getMessage()) as $line) {
        fwrite(STDERR, 'ERROR: ' . $line . PHP_EOL);
    }
    exit(1);
}
foreach ($client->getMessages() as $line) {
    fwrite(STDERR, $line . PHP_EOL);
}
$class = '\\apisnetworks\\Beacon\\Formatter\\' . ucwords($format);
$class::format($result);
