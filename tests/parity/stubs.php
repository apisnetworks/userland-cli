<?php
// Just enough of symfony/console for Beacon's EvalCommand class to load, so
// its static parseArgs() can be called without installing Beacon's vendor tree.
namespace Symfony\Component\Console\Command { class Command {} }
namespace Symfony\Component\Console\Input {
    interface InputInterface {}
    class InputArgument { const REQUIRED = 1; const OPTIONAL = 2; const IS_ARRAY = 4; }
    class InputOption { const VALUE_NONE = 1; const VALUE_REQUIRED = 2; }
}
namespace Symfony\Component\Console\Output { interface OutputInterface {} }
namespace {
    error_reporting(0);
    ini_set('display_errors', '0');
    /** Load the parts of a Beacon checkout the parity tests compare against. */
    function load_beacon(string $root): void {
        $src = rtrim($root, '/') . '/src/apisnetworks/Beacon';
        foreach (['FormatterInterface.php', 'Formatter/Php.php', 'Formatter/Json.php', 'Formatter/Bash.php', 'Commands/EvalCommand.php'] as $f) {
            require_once "$src/$f";
        }
    }
}
