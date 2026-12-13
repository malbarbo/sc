#include <stdio.h>
//%%
int f(void) { return 3; }
//%%
int n = f();
//%%
int a[2] = { n, n + 1 };
//%%
static int k = n * 2;
//%%
n = 10;
//%%
_Thread_local int t = n;
//%%
int main(void) { printf("%d %d %d %d\n", n, a[0], a[1], k); }
