<?php
// Run test classes that extend TestFramework:  php run.php SomeTest.php ...
// Each file is expected to load TestFramework.php itself, as the panel's do.
$failed = 0;
$ran = 0;
foreach (\array_slice($argv, 1) as $file) {
    $known = get_declared_classes();
    require $file;
    foreach (array_diff(get_declared_classes(), $known) as $class) {
        if (!is_subclass_of($class, 'TestFramework')) {
            continue;
        }
        foreach (get_class_methods($class) as $method) {
            if (0 !== strncmp($method, 'test', 4)) {
                continue;
            }
            $ran++;
            try {
                (new $class)->runTest($method);
                echo "ok   $class::$method\n";
            } catch (\Throwable $e) {
                $failed++;
                echo "FAIL $class::$method\n     ", str_replace("\n", "\n     ", $e->getMessage()), "\n";
            }
        }
    }
}
printf("%d tests, %d assertions, %d failed\n", $ran, TestFramework::$assertions, $failed);
exit($failed || !$ran ? 1 : 0);
