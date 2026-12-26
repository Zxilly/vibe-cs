// Stand in for the local compositor. No installed game or graphics files needed.
let request = '';
for await (const chunk of process.stdin) request += chunk;
const { fail, wait } = JSON.parse(request);
if (fail) {
  console.error('private diagnostic');
  process.exitCode = 1;
} else if (wait) {
  process.stdout.write('started');
  setTimeout(() => process.stdout.end('finished'), 5000);
} else {
  process.stdout.write(Buffer.from([0, 255, 0]));
  process.stdout.write(request);
}
