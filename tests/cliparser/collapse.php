<?php
// Reference for collapse(): one JSON value per input line, written by the
// panel's \Opcenter\CliParser::collapse() and NUL-terminated.
//   php collapse.php < values
require __DIR__ . '/CliParser.php';
foreach (explode("\n", stream_get_contents(STDIN)) as $line) {
    if ($line === '') {
        continue;
    }
    echo \Opcenter\CliParser::collapse(json_decode($line, true)), "\0";
}
