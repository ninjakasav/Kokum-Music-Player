# shellcheck shell=bash disable=SC2034
# What the packages are built with. GitHub installs the same.
export ANDROID_HOME=${ANDROID_HOME:-$HOME/Android/Sdk}
ndk_version=30.0.16248370
tools_version=36.0.0
platform_version=android-37.0
export ANDROID_NDK_HOME=$ANDROID_HOME/ndk/$ndk_version
tools=$ANDROID_HOME/build-tools/$tools_version
platform=$ANDROID_HOME/platforms/$platform_version/android.jar
