# Регистрация тестов для CTest. Список генерирует ./test из файлов TEST_MAPPING.
cmake_minimum_required(VERSION 3.29)  # ctest --tests-from-file
project(godtest LANGUAGES NONE)
enable_testing()
include("${GODTEST_TESTS}")
