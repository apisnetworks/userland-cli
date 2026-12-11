<?php
// Reference for YAML output: one JSON value per input line, dumped by
// Symfony's Yaml component at the given inline depth with an indent of 2,
// NUL-terminated.
//   php yaml.php /path/to/symfony-yaml-checkout INLINE < values
error_reporting(0);
ini_set('display_errors', '0');
$root = rtrim($argv[1], '/');
if (!function_exists('trigger_deprecation')) {
    function trigger_deprecation(...$args): void {}
}
// Only the component's own classes are loaded, from the checkout as it is.
spl_autoload_register(function (string $class) use ($root): void {
    $prefix = 'Symfony\\Component\\Yaml\\';
    if (strncmp($class, $prefix, strlen($prefix)) === 0) {
        $file = $root . '/' . str_replace('\\', '/', substr($class, strlen($prefix))) . '.php';
        if (is_file($file)) {
            require_once $file;
        }
    }
});
$inline = (int) $argv[2];
foreach (explode("\n", stream_get_contents(STDIN)) as $line) {
    if ($line === '') {
        continue;
    }
    echo \Symfony\Component\Yaml\Yaml::dump(json_decode($line, true), $inline, 2), "\0";
}
