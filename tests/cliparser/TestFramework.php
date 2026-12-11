<?php
// Stand-in for the panel's TestFramework, so its parser tests can run
// outside the panel: just the assertions, and \Opcenter\CliParser backed by
// cpcmd (see CliParser.php).  Loaded by the suite's own
//   require_once dirname(__DIR__, 1) . '/TestFramework.php';
require_once __DIR__ . '/CliParser.php';

class AssertionFailed extends \Exception {}

class TestFramework
{
    /** Assertions made, across all tests */
    public static $assertions = 0;

    protected function setUp(): void {}
    protected function tearDown(): void {}

    public function runTest(string $method): void
    {
        $this->setUp();
        try {
            $this->$method();
        } finally {
            $this->tearDown();
        }
    }

    private static function show($value): string
    {
        return \is_float($value) ? 'float(' . var_export($value, true) . ')' : var_export($value, true);
    }

    private function check(bool $holds, string $what, string $message): void
    {
        self::$assertions++;
        if (!$holds) {
            throw new AssertionFailed(('' === $message ? '' : $message . "\n") . $what);
        }
    }

    public function assertSame($expected, $actual, string $message = ''): void
    {
        $this->check($expected === $actual,
            "expected: " . self::show($expected) . "\nactual:   " . self::show($actual), $message);
    }

    public function assertEquals($expected, $actual, string $message = ''): void
    {
        $this->check($expected == $actual,
            "expected: " . self::show($expected) . "\nactual:   " . self::show($actual), $message);
    }

    public function assertNotSame($expected, $actual, string $message = ''): void
    {
        $this->check($expected !== $actual, "both are " . self::show($actual), $message);
    }

    public function assertTrue($actual, string $message = ''): void
    {
        $this->check(true === $actual, "expected true, got " . self::show($actual), $message);
    }

    public function assertFalse($actual, string $message = ''): void
    {
        $this->check(false === $actual, "expected false, got " . self::show($actual), $message);
    }

    public function assertNull($actual, string $message = ''): void
    {
        $this->check(null === $actual, "expected null, got " . self::show($actual), $message);
    }

    public function assertCount(int $expected, $actual, string $message = ''): void
    {
        $this->check($expected === \count($actual), "expected $expected elements, got " . \count($actual), $message);
    }
}
