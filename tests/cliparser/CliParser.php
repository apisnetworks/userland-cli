<?php
// \Opcenter\CliParser as the panel's tests call it, answered by the Rust
// parser: each call runs cpcmd (named by $CPCMD_BIN) and decodes
// what it prints.
//
// With $CLIPARSER_BEACON naming a Beacon checkout, parseArgs() is answered
// by Beacon's PHP parser instead, to see the same tests pass on the code the
// Rust parser was ported from.
//
// collapse() is the panel's function as it is.

namespace Opcenter;

if ($beacon = getenv('CLIPARSER_BEACON')) {
    require_once getenv('CLIPARSER_STUBS');
    load_beacon($beacon);
}

class CliParser
{
    private static function run(array $args, string $input): string
    {
        $bin = getenv('CPCMD_BIN') ?: 'cpcmd';
        $proc = proc_open(array_merge([$bin], $args), [0 => ['pipe', 'r'], 1 => ['pipe', 'w'], 2 => STDERR], $pipes);
        if (!\is_resource($proc)) {
            throw new \RuntimeException("Cannot run $bin");
        }
        fwrite($pipes[0], $input);
        fclose($pipes[0]);
        $out = stream_get_contents($pipes[1]);
        fclose($pipes[1]);
        if (0 !== proc_close($proc)) {
            throw new \RuntimeException("$bin " . implode(' ', $args) . ' failed');
        }
        $out = rtrim($out, "\n");
        if (0 === strncmp($out, 'ERR ', 4)) {
            throw new \RuntimeException(substr($out, 4));
        }

        return $out;
    }

    /**
     * Parse one command-line argument
     *
     * The panel's parser also takes the argument already split into pieces
     * (as preg_split('//', ...) gives); the pieces are joined back here.
     *
     * @param string|array $args
     * @return mixed
     */
    public static function parseArgs($args, int $inlist = 0)
    {
        if (getenv('CLIPARSER_BEACON')) {
            return \apisnetworks\Beacon\Commands\EvalCommand::parseArgs($args);
        }
        $text = \is_array($args) ? implode('', $args) : (string)$args;
        $json = self::run(['__parse-args', '--typed'], $text . "\0");

        return json_decode($json, true, 512, JSON_THROW_ON_ERROR);
    }

    /**
     * Write a value as one command-line argument
     *
     * The panel's own collapse(), unchanged.  The Rust side carries a port of
     * it (beacon::collapse); tests/cliparser.sh compares the two.
     */
    public static function collapse($args): string {
        if (\is_array($args)) {
           $str = '';
           foreach ($args as $key => $arg) {
              if (!\is_int($key)) {
                 $str .= $key . ':';
              }
              $str .= self::collapse($arg);
              $str .= ',';
           }

           return '[' . rtrim($str, ',') . ']';
        }

        if (\is_bool($args)) {
           return $args ? 'true' : 'false';
        }

        if (null === $args) {
           return 'None';
        }

        return (string)$args;
    }
}
