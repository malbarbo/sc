#include <setjmp.h>
#include <stdio.h>
//%%
jmp_buf env;
//%%
if (setjmp(env) == 0) { puts("first"); longjmp(env, 1); } else puts("again");
//%%
int main(void) { puts("main"); }
